import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { inspect } from "node:util";
import {
	app,
	BrowserWindow,
	dialog,
	ipcMain,
	Menu,
	Notification,
	nativeImage,
	nativeTheme,
	powerMonitor,
	shell,
	Tray,
	utilityProcess,
} from "electron";

// @lore: Dirname — CJS output (esbuild) has __dirname; ESM (dev/tsx) requires fileURLToPath(import.meta.url)
const Dirname =
	typeof __dirname === "string" ? __dirname : path.dirname(fileURLToPath(import.meta.url));

import { latestBackupPath } from "@hyperidle/db";
import { versionFits } from "@hyperidle/domain-model";
import { buildAppMenuTemplate } from "./app-menu.js";
import { startAutoUpdater } from "./auto-update.js";
import { getPort, startServer, waitForHealth } from "./boot-server.js";
import type { ClientConfig } from "./client-config.js";
import { loadClientConfig, migrateWindowState, saveClientConfig } from "./client-config.js";
import type { LogRotator } from "./log-rotation.js";
import { createLogRotator } from "./log-rotation.js";
import { resolveMigrationsFolder, runMigrations } from "./migrate.js";
import { superviseRunner } from "./runner-restart.js";
import { keepPersonKey, readPersonKey } from "./safe-credentials.js";
import { resolveShellPath } from "./shell-path.js";
import { cancelSignIn, type Provider, SignInCancelled, signIn } from "./sign-in.js";
import { registerSpeechHandlers } from "./speech.js";
import { guardContents } from "./window-guard.js";

/** Current runner child process; updated each time forkRunner succeeds. */
let runnerChild: Electron.UtilityProcess | null = null;

function log(message: string, data?: Record<string, unknown>): void {
	const ts = new Date().toISOString();
	const suffix = data ? ` ${JSON.stringify(data)}` : "";
	process.stderr.write(`${ts} [desktop] ${message}${suffix}\n`);
}

// @lore: IS_DEV — app.isPackaged is false when running electron . from source; do not use NODE_ENV to distinguish dev from production in Electron
export const IS_DEV = !app.isPackaged;
const PRELOAD_PATH = path.resolve(Dirname, IS_DEV ? "../dist/preload.js" : "preload.js");

/** Built only on a Mac (`__scripts__/build-speech-helper.sh`); without it the record button is hidden. */
const SPEECH_HELPER = IS_DEV
	? path.resolve(Dirname, "..", "native", "speech", "build", "speech-helper")
	: path.join(process.resourcesPath ?? "", "speech-helper");

/** What the preload reads from its own argv: the key, version, and whether this app can write down speech. */
function windowArguments(apiKey: string): string[] {
	return [
		`--api-key=${apiKey}`,
		`--app-version=${app.getVersion()}`,
		`--platform=${process.platform}`,
		...(fs.existsSync(SPEECH_HELPER) ? ["--speech"] : []),
	];
}

export function resolveDataDir(userDataDir: string): string {
	return path.join(userDataDir, "hyperidle-pg");
}

export async function waitForRemoteHealth(
	serverUrl: string,
	timeoutMs = 30_000,
	clientVersion?: string,
): Promise<void> {
	const url = `${serverUrl.replace(/\/$/, "")}/api/health`;
	const deadline = Date.now() + timeoutMs;

	while (Date.now() < deadline) {
		try {
			const response = await fetch(url);
			if (response.ok) {
				if (clientVersion) {
					const body = (await response.json()) as { version?: string };
					if (body.version && !versionFits(clientVersion, body.version)) {
						throw new Error(
							`Please update HyperIdle to work with this server. (desktop: ${clientVersion}, server: ${body.version})`,
						);
					}
				}
				return;
			}
		} catch (err) {
			// Re-throw version mismatch immediately — no retry.
			if (err instanceof Error && err.message.startsWith("Please update")) throw err;
			// Server not ready yet; retry after a short delay.
		}
		if (Date.now() + 100 < deadline) {
			await new Promise<void>((resolve) => setTimeout(resolve, 100));
		} else {
			break;
		}
	}

	throw new Error(
		`Remote health check failed: server at ${url} did not respond within ${timeoutMs}ms`,
	);
}

// @lore: the Paper canvas in core-ui's tokens.css, light or dark like the computer, painted before the page loads.
function paperCanvas(): string {
	return nativeTheme.shouldUseDarkColors ? "#141310" : "#faf8f4";
}

interface SecretsFile {
	apiKey: string;
}

export function readOrGenerateApiKey(secretsPath: string): string {
	if (fs.existsSync(secretsPath)) {
		try {
			const raw = fs.readFileSync(secretsPath, "utf-8");
			const parsed = JSON.parse(raw) as SecretsFile;
			if (parsed.apiKey && typeof parsed.apiKey === "string") {
				return parsed.apiKey;
			}
		} catch {
			// Corrupt file — regenerate
		}
	}

	const apiKey = crypto.randomBytes(32).toString("hex");
	const data = JSON.stringify({ apiKey });
	fs.writeFileSync(secretsPath, data, { mode: 0o600 });
	return apiKey;
}

/**
 * The menus say HyperIdle, not the package name. The data and logs folders were named after the
 * package and stay there: renaming the app must not move anyone's database.
 */
export function nameTheApp(): void {
	const userData = app.getPath("userData");
	const logs = app.getPath("logs");
	app.setName("HyperIdle");
	app.setPath("userData", userData);
	app.setPath("logs", logs);
}

// @lore: checkSingleInstanceLock — must be called BEFORE app.whenReady(); a second instance starts initialization before quitting otherwise
export function checkSingleInstanceLock(): boolean {
	const gotLock = app.requestSingleInstanceLock();
	if (!gotLock) {
		app.quit();
		return false;
	}
	return true;
}

export interface ServerHandleLike {
	readonly httpServer: {
		address(): { port: number } | string | null;
		close(cb?: (err?: Error) => void): void;
	};
	readonly dispose: () => Promise<void> | void;
}

export function getBeforeQuitHandler(
	serverHandle: ServerHandleLike | null,
	logRotator: LogRotator | null,
): (event?: { preventDefault(): void }) => void {
	let shutdownPromise: Promise<void> | null = null;
	let shutdownComplete = false;
	return (event?: { preventDefault(): void }): void => {
		if (shutdownComplete) return;
		event?.preventDefault();
		if (shutdownPromise) return;

		logRotator?.detach();
		shutdownPromise = Promise.resolve(serverHandle?.dispose())
			.catch((error: unknown) => {
				log("server shutdown failed", {
					error: error instanceof Error ? error.message : String(error),
				});
			})
			.finally(() => {
				shutdownComplete = true;
				app.quit();
			});
	};
}

async function showStartupError(
	message: string,
	detail: string,
	logDir: string,
	dbPath?: string,
): Promise<void> {
	const buttons = ["Open Logs", "Quit"];
	const result = await dialog.showMessageBox({
		type: "error",
		title: "HyperIdle",
		message,
		detail,
		buttons,
		defaultId: 1,
	});

	if (result.response === 0) {
		await shell.openPath(logDir);
		if (dbPath) {
			shell.showItemInFolder(dbPath);
		}
	}

	app.quit();
}

let logRotator: LogRotator | null = null;
// Handler set by bootLocalMode so the second-instance event can reopen the window.
let reopenHandler: (() => void) | null = null;

function exitAfterCrash(label: string, reason: unknown): void {
	const message =
		reason instanceof Error ? reason.message : inspect(reason, { customInspect: false });
	const details = reason instanceof Error ? (reason.stack ?? message) : message;
	const line = `FATAL (${label}): ${details}\n`;
	try {
		if (logRotator) logRotator.writeSync(line);
		else fs.writeSync(2, line);
	} catch {
		// Keep the error dialog available if writing the log fails.
	}

	dialog.showErrorBox(
		"HyperIdle encountered an unexpected error",
		`${message}\n\nCheck logs at ${app.getPath("logs")}`,
	);
	app.exit(1);
}

/**
 * Local mode's quit closes the windows and keeps the server and its agents running.
 * A Mac logout or shutdown must go through, or macOS cancels it.
 */
export function makeLocalBeforeQuitHandler(
	onHide: () => void,
	systemShuttingDown: () => boolean,
): (event?: { preventDefault(): void }) => void {
	return (event?: { preventDefault(): void }): void => {
		if (systemShuttingDown()) return;
		event?.preventDefault();
		onHide();
	};
}

/**
 * Returns true when the login item should be registered for the first time.
 * Respects a prior user toggle by checking the saved flag.
 */
export function shouldRegisterLoginItem(
	config: Pick<ClientConfig, "loginItemSet">,
	isPackaged: boolean,
): boolean {
	if (!isPackaged) return false;
	if (config.loginItemSet) return false;
	return true;
}

/**
 * Returns a handler that shows the dock and focuses or recreates the window.
 * createWindow must open a window on the already-running server — never boot a new one.
 */
export function makeReopenWindowHandler(createWindow: () => void): () => void {
	return (): void => {
		app.dock?.show();
		const windows = BrowserWindow.getAllWindows();
		if (windows.length > 0) {
			const win = windows[0];
			if (win && !win.isDestroyed()) {
				if (win.isMinimized()) win.restore();
				win.show();
				win.focus();
				return;
			}
		}
		createWindow();
	};
}

// @lore: isEntrypoint — process.versions.electron exists in Electron but not Vitest/Node; guards against boot side-effects when tests import this module
/* c8 ignore start */
const isEntrypoint = "electron" in process.versions;

if (isEntrypoint) {
	process.on("uncaughtException", (error) => exitAfterCrash("uncaught exception", error));
	process.on("unhandledRejection", (reason) => exitAfterCrash("unhandled rejection", reason));
	nameTheApp();
	// Single-instance lock must run before app.whenReady()
	if (!checkSingleInstanceLock()) {
		// nothing
	} else {
		app.on("second-instance", (): void => {
			if (reopenHandler) {
				reopenHandler();
				return;
			}
			const windows = BrowserWindow.getAllWindows();
			if (windows.length > 0) {
				const win = windows[0];
				if (win && !win.isDestroyed()) {
					if (win.isMinimized()) win.restore();
					win.focus();
				}
			}
		});

		void startApp();
	}
}
/* c8 ignore stop */

interface BootContext {
	userDataDir: string;
	logDir: string;
	configPath: string;
	credentialsPath: string;
}

/** The last sign-in's ID token, for the server it was meant for. */
let signedIn: { serverUrl: string; idToken: string } | null = null;

// ---- folder management (desktop-only feature) ----

interface FolderInfo {
	name: string;
	/** Absolute path the symlink resolves to. */
	path: string;
	isGit: boolean;
	isMissing: boolean;
}

/** Sanitize an agent name to a directory component, matching agent-space.ts logic. */
function sanitizeAgentName(name: string): string {
	return (
		name
			.trim()
			.replace(/[/\\<>:"|?*]/g, "")
			.replace(/\p{Cc}/gu, "")
			.replace(/\s+/g, "-")
			.replace(/^-+|-+$/g, "")
			.slice(0, 64) || "agent"
	);
}

function computeAgentSpacePath(agentName: string): string {
	const root = process.env.HYPERIDLE_SPACES_DIR ?? path.join(os.homedir(), ".hyperidle", "spaces");
	return path.join(root, sanitizeAgentName(agentName));
}

const RESERVED_FOLDER_NAMES = new Set([
	"conversations",
	"tasks",
	".codex-owner",
	".git",
	".",
	"..",
]);

function listFolderEntries(spacePath: string): FolderInfo[] {
	if (!fs.existsSync(spacePath)) return [];
	const results: FolderInfo[] = [];
	for (const entry of fs.readdirSync(spacePath)) {
		if (RESERVED_FOLDER_NAMES.has(entry)) continue;
		const entryPath = path.join(spacePath, entry);
		try {
			const stat = fs.lstatSync(entryPath);
			if (!stat.isSymbolicLink()) continue;
			const target = fs.readlinkSync(entryPath);
			const resolved = path.resolve(spacePath, target);
			const isMissing = !fs.existsSync(entryPath);
			const isGit = !isMissing && fs.existsSync(path.join(entryPath, ".git"));
			results.push({ name: entry, path: resolved, isGit, isMissing });
		} catch {
			// Skip unreadable entries.
		}
	}
	return results;
}

function addFolderEntry(
	spacePath: string,
	folderPath: string,
	name?: string,
): { ok: boolean; code?: string } {
	const folderName = name ?? path.basename(folderPath);
	if (RESERVED_FOLDER_NAMES.has(folderName)) return { ok: false, code: "RESERVED_NAME" };
	if (folderName.includes("/") || folderName.includes("\\"))
		return { ok: false, code: "INVALID_NAME" };
	if (!folderName) return { ok: false, code: "INVALID_NAME" };
	const targetPath = path.join(spacePath, folderName);
	const targetStat = (() => {
		try {
			return fs.lstatSync(targetPath);
		} catch {
			return null;
		}
	})();
	if (targetStat !== null) return { ok: false, code: "CONFLICT" };
	if (!fs.existsSync(folderPath)) return { ok: false, code: "SOURCE_NOT_FOUND" };
	if (!fs.statSync(folderPath).isDirectory()) return { ok: false, code: "SOURCE_NOT_DIRECTORY" };
	fs.mkdirSync(spacePath, { recursive: true });
	fs.symlinkSync(folderPath, targetPath);
	return { ok: true };
}

function removeFolderEntry(spacePath: string, folderName: string): { ok: boolean; code?: string } {
	const entryPath = path.join(spacePath, folderName);
	let stat: fs.Stats;
	try {
		stat = fs.lstatSync(entryPath);
	} catch {
		return { ok: false, code: "NOT_FOUND" };
	}
	if (!stat.isSymbolicLink()) return { ok: false, code: "NOT_A_SYMLINK" };
	fs.unlinkSync(entryPath);
	return { ok: true };
}

async function fetchAgentSpacePath(
	serverUrl: string,
	personKey: string,
	agentId: string,
): Promise<string | null> {
	try {
		const res = await fetch(`${serverUrl}/api/actions/open_user`, {
			method: "POST",
			headers: { "X-API-Key": personKey, "Content-Type": "application/json" },
			body: JSON.stringify({ id: agentId }),
		});
		if (!res.ok) return null;
		const body = (await res.json()) as { data?: { user?: { name?: string; run?: boolean } } };
		const name = body.data?.user?.name;
		if (!name) return null;
		// @lore: All runs for one owner share one space: "Codex for Pat" normalises to "Claude for Pat" (inbox-work.ts pattern).
		const run = body.data?.user?.run;
		const spaceName = run ? name.replace(/^[^ ]+ for /, "Claude for ") : name;
		return computeAgentSpacePath(spaceName);
	} catch {
		return null;
	}
}

function registerFolderHandlers(
	deps:
		| { serverUrl: string; credentialsPath: string; personKey?: undefined }
		| { serverUrl: string; personKey: string; credentialsPath?: undefined },
): void {
	// @lore: Local mode has no credentials.json (the apiKey IS the person's key); shared mode reads credentials.json set at sign-in.
	const resolveKey = (): string =>
		deps.personKey ?? readPersonKey(deps.credentialsPath ?? "") ?? "";

	ipcMain.handle("folder:pick", async (): Promise<string | null> => {
		const result = await dialog.showOpenDialog({
			properties: ["openDirectory"],
			title: "Add a folder to this agent's space",
			buttonLabel: "Add Folder",
		});
		return result.canceled ? null : (result.filePaths[0] ?? null);
	});

	ipcMain.handle("folder:list", async (_event: unknown, agentId: string): Promise<FolderInfo[]> => {
		const spacePath = await fetchAgentSpacePath(deps.serverUrl, resolveKey(), agentId);
		if (!spacePath) return [];
		return listFolderEntries(spacePath);
	});

	ipcMain.handle(
		"folder:add",
		async (
			_event: unknown,
			agentId: string,
			folderPath: string,
			name?: string,
		): Promise<{ ok: boolean; code?: string }> => {
			const spacePath = await fetchAgentSpacePath(deps.serverUrl, resolveKey(), agentId);
			if (!spacePath) return { ok: false, code: "AGENT_NOT_FOUND" };
			return addFolderEntry(spacePath, folderPath, name);
		},
	);

	ipcMain.handle(
		"folder:remove",
		async (
			_event: unknown,
			agentId: string,
			folderName: string,
		): Promise<{ ok: boolean; code?: string }> => {
			const spacePath = await fetchAgentSpacePath(deps.serverUrl, resolveKey(), agentId);
			if (!spacePath) return { ok: false, code: "AGENT_NOT_FOUND" };
			return removeFolderEntry(spacePath, folderName);
		},
	);
}

function registerCommonIpcHandlers(ctx: BootContext): void {
	registerSpeechHandlers(SPEECH_HELPER);
	// First start's "Join a company on a server": the person signs in in their browser, the server
	// hands back their own key; that key is kept and the app reopens on the server as them.
	ipcMain.handle("backend:cancel-join", () => cancelSignIn());
	ipcMain.handle(
		"backend:join",
		async (
			_event: unknown,
			form: { address: string; company?: string },
		): Promise<{ ok: boolean; problem?: string; needsTeam?: boolean; cancelled?: boolean }> => {
			const trimmed = form.address.trim().replace(/\/$/, "");
			const serverUrl = /^https?:\/\//.test(trimmed) ? trimmed : `https://${trimmed}`;
			if (!URL.canParse(serverUrl)) return { ok: false, problem: "That is not a server address." };
			const where = await fetch(`${serverUrl}/api/join`).catch(() => null);
			if (!where) return { ok: false, problem: `${serverUrl} did not answer.` };
			if (where.status === 404)
				return { ok: false, problem: "This server has no sign-in, so nobody can join it." };
			if (!where.ok) return { ok: false, problem: "The server's sign-in service did not answer." };
			const provider = (await where.json()) as Provider;
			// Kept for the second try when a new server first needs its team named.
			if (signedIn?.serverUrl !== serverUrl) {
				const idToken = await signIn(provider, (url) => shell.openExternal(url)).catch(
					(error: unknown) => (error instanceof Error ? error : new Error(String(error))),
				);
				if (idToken instanceof SignInCancelled) return { ok: false, cancelled: true };
				if (idToken instanceof Error) return { ok: false, problem: idToken.message };
				signedIn = { serverUrl, idToken };
			}
			const res = await fetch(`${serverUrl}/api/join`, {
				method: "POST",
				headers: {
					Authorization: `Bearer ${signedIn.idToken}`,
					"Content-Type": "application/json",
				},
				body: JSON.stringify({ company: form.company }),
			}).catch(() => null);
			if (!res) return { ok: false, problem: `${serverUrl} did not answer.` };
			if (res.status === 401) signedIn = null;
			const body = (await res.json().catch(() => ({}))) as {
				key?: string;
				error?: string;
				details?: { needsTeam?: boolean };
			};
			if (!body.key) {
				return {
					ok: false,
					problem: body.error ?? "That did not work.",
					...(body.details?.needsTeam ? { needsTeam: true } : {}),
				};
			}
			if (!keepPersonKey(ctx.credentialsPath, body.key))
				return { ok: false, problem: "The keychain is unavailable, so your key cannot be kept." };
			saveClientConfig(ctx.configPath, { backendMode: "shared", serverUrl });
			app.relaunch();
			app.exit(0);
			return { ok: true };
		},
	);
	ipcMain.handle(
		"runner:state",
		(_event: unknown, agentId: string): Promise<{ held: boolean; movedAway: boolean } | null> => {
			const child = runnerChild;
			if (!child) return Promise.resolve(null);
			return askRunner(child, "state", agentId, 3_000);
		},
	);
	ipcMain.handle(
		"runner:move-here",
		(_event: unknown, agentId: string): Promise<{ held: boolean; movedAway: boolean } | null> => {
			const child = runnerChild;
			if (!child) return Promise.resolve(null);
			return askRunner(child, "take", agentId, 10_000);
		},
	);
}

function bindWindowStatePersistence(mainWindow: BrowserWindow, configPath: string): void {
	const saveState = (): void => {
		if (!mainWindow.isDestroyed()) {
			const bounds = mainWindow.getBounds();
			saveClientConfig(configPath, {
				windowState: {
					...bounds,
					isMaximized: mainWindow.isMaximized(),
					isFullScreen: mainWindow.isFullScreen(),
				},
			});
		}
	};

	let resizeMoveTimer: ReturnType<typeof setTimeout> | null = null;
	const debouncedSaveState = (): void => {
		if (resizeMoveTimer) clearTimeout(resizeMoveTimer);
		resizeMoveTimer = setTimeout(saveState, 500);
	};

	mainWindow.on("resize", debouncedSaveState);
	mainWindow.on("move", debouncedSaveState);
	mainWindow.on("close", saveState);
	mainWindow.on("enter-full-screen", saveState);
	mainWindow.on("leave-full-screen", saveState);
}

async function runMigrationsWithRetry(
	dbPath: string,
	migrationsFolder: string,
	logDir: string,
): Promise<boolean> {
	let migrated = false;
	while (!migrated) {
		try {
			await runMigrations(dbPath, migrationsFolder);
			migrated = true;
		} catch (err) {
			const msg = err instanceof Error ? err.message : "";
			if (msg.includes("locked") || msg.includes("55P03")) {
				const response = await dialog.showMessageBox({
					type: "warning",
					title: "HyperIdle",
					message: "Database is locked by another process.",
					detail: "Close other instances of HyperIdle and try again.",
					buttons: ["Retry", "Quit"],
					defaultId: 0,
				});
				if (response.response === 1) {
					app.quit();
					return false;
				}
			} else if (err instanceof Error && /downgrade/i.test(err.message)) {
				const backupFolder = path.dirname(dbPath);
				const backup = await latestBackupPath(dbPath);
				const backupDetail = backup
					? `Update HyperIdle, or restore a backup made before the upgrade.\n\nBackups folder: ${backupFolder}`
					: "Update HyperIdle to open this database. No local backups were found.";
				const response = await dialog.showMessageBox({
					type: "error",
					title: "HyperIdle",
					message: "This database was used with a newer version of HyperIdle.",
					detail: backupDetail,
					buttons: ["Open Backups Folder", "Quit"],
					defaultId: 1,
				});
				if (response.response === 0) {
					await shell.openPath(backupFolder);
				}
				app.quit();
				return false;
			} else {
				await showStartupError(
					"Database migration failed.",
					`${(err as Error).message}\n\nYour data is safe.`,
					logDir,
					dbPath,
				);
				return false;
			}
		}
	}
	return true;
}

async function stopLocalServer(
	handle: ServerHandleLike | null,
	rotator: LogRotator | null,
): Promise<void> {
	rotator?.detach();
	try {
		await handle?.dispose();
	} catch (err) {
		log("stop: server dispose failed", { error: (err as Error).message });
	}
	app.exit(0);
}

function createTrayIcon(): ReturnType<typeof nativeImage.createFromPath> {
	const iconFile = "TrayIconTemplate.png";
	// @lore: tray icon path — packaged app reads from Resources/; dev reads from build/ next to src/
	const iconPath = app.isPackaged
		? path.join(process.resourcesPath ?? "", iconFile)
		: path.resolve(Dirname, "..", "build", iconFile);
	const icon = nativeImage.createFromPath(iconPath);
	icon.setTemplateImage(true);
	return icon;
}

function askRunner(
	child: Electron.UtilityProcess,
	type: "state" | "take",
	agentId: string,
	timeoutMs: number,
): Promise<{ held: boolean; movedAway: boolean } | null> {
	return new Promise<{ held: boolean; movedAway: boolean } | null>((resolve) => {
		const reqId = crypto.randomUUID();
		let settled = false;
		const done = (result: { held: boolean; movedAway: boolean } | null): void => {
			if (settled) return;
			settled = true;
			child.off("message", handler);
			child.off("exit", onExit);
			clearTimeout(timer);
			resolve(result);
		};
		const handler = (msg: unknown): void => {
			const m = msg as {
				type?: string;
				reqId?: string;
				held?: boolean;
				movedAway?: boolean;
			} | null;
			if (m?.type === "state" && m.reqId === reqId) {
				done({ held: m.held ?? false, movedAway: m.movedAway ?? false });
			}
		};
		const onExit = (): void => done(null);
		const timer = setTimeout(() => done(null), timeoutMs);
		child.on("message", handler);
		child.on("exit", onExit);
		child.postMessage({ type, agentId, reqId });
	});
}

// @lore: forkRunner — runner.cjs only exists after build:local; dev mode runs from TypeScript source via tsx.
function forkRunner(
	serverUrl: string,
	apiKey: string,
	dataDir: string,
	logDir: string,
): (() => Promise<void>) | null {
	const runnerBundle = path.join(Dirname, "runner.cjs");
	const runnerEntry = fs.existsSync(runnerBundle)
		? runnerBundle
		: IS_DEV
			? path.resolve(Dirname, "../../runner/src/runner-entry.ts")
			: null;

	if (runnerEntry === null) {
		log("runner bundle not found, skipping fork", { runnerBundle });
		return null;
	}

	// Capture narrowed (non-null) value so the launch() closure sees string, not string|null.
	const entry: string = runnerEntry;

	const runnerDrizzleDir = app.isPackaged
		? path.join(process.resourcesPath ?? "", "runner-drizzle")
		: path.resolve(Dirname, "..", "..", "..", "framework", "runner-db", "drizzle");

	const launch = (): Electron.UtilityProcess => {
		const env: Record<string, string> = {};
		for (const [k, v] of Object.entries(process.env)) {
			if (v !== undefined) env[k] = v;
		}
		env.HYPERIDLE_SERVER_URL = serverUrl;
		env.HYPERIDLE_API_KEY = apiKey;
		env.HYPERIDLE_DATA_DIR = dataDir;
		env.HYPERIDLE_RUNNER_DRIZZLE_DIR = runnerDrizzleDir;
		env.HYPERIDLE_VERSION = app.getVersion();

		const forkOptions: Electron.ForkOptions = { env, stdio: ["ignore", "inherit", "pipe"] };
		if (entry.endsWith(".ts")) {
			// In dev mode, tsx transforms TypeScript at runtime via the ESM loader.
			const tsxEsm = path.resolve(Dirname, "../../../node_modules/tsx/dist/esm/index.mjs");
			forkOptions.execArgv = ["--import", tsxEsm];
		}

		log("forkRunner launching", { entry, serverUrl, dataDir, runnerDrizzleDir });
		const child = utilityProcess.fork(entry, [], forkOptions);
		runnerChild = child;
		child.once("spawn", () => {
			child.stderr?.on("data", (chunk: Buffer) => process.stderr.write(chunk));
		});
		child.on("error", (type, location) => log("runner fatal error", { type, location }));
		child.once("exit", () => {
			if (runnerChild === child) runnerChild = null;
		});
		child.on("message", (msg: unknown) => {
			const m = msg as { type?: string; text?: string } | null;
			if (m?.type === "notice" && typeof m.text === "string") {
				if (Notification.isSupported()) {
					new Notification({ title: "HyperIdle", body: m.text }).show();
				}
				if (m.text.startsWith("Please update")) {
					void dialog.showMessageBox({ type: "warning", title: "HyperIdle", message: m.text });
				}
			}
		});
		return child;
	};

	return superviseRunner(
		launch,
		() => {
			const title = "Agent runner stopped";
			const body = `The agent runner stopped unexpectedly and could not restart. Check logs at ${logDir}.`;
			if (Notification.isSupported()) new Notification({ title, body }).show();
			else dialog.showErrorBox(title, body);
		},
		log,
	);
}

async function bootLocalMode(ctx: BootContext, apiKey: string): Promise<void> {
	log("boot:local start", { userDataDir: ctx.userDataDir, isDev: IS_DEV });

	const dbPath = resolveDataDir(ctx.userDataDir);
	log("boot:local db", { dbPath });
	const clientConfig = loadClientConfig(ctx.configPath);

	const migrationsFolder = resolveMigrationsFolder();
	log("boot:local migrations", { migrationsFolder, exists: fs.existsSync(migrationsFolder) });
	const migrated = await runMigrationsWithRetry(dbPath, migrationsFolder, ctx.logDir);
	if (!migrated) {
		log("boot:local migrations failed or cancelled");
		return;
	}
	log("boot:local migrations complete");

	// Apply factory bootstrap after migrations — idempotent; system actor row must exist before first request
	try {
		const { createPgliteDb } = await import("@hyperidle/db");
		const { applyFactoryCoreState } = await import("@hyperidle/core-api");
		const handle = await createPgliteDb(dbPath);
		try {
			await applyFactoryCoreState(handle.db);
			log("boot:local factory bootstrap complete");
		} finally {
			await handle.close();
		}
	} catch (err) {
		log("boot:local factory bootstrap FAILED (non-fatal)", {
			error: (err as Error).message,
		});
		// Non-fatal: the server will start but may be missing factory rows.
		// The next launch will retry.
	}

	process.env.DATABASE_URL = dbPath;
	process.env.HYPERIDLE_API_KEY = apiKey;
	process.env.HYPERIDLE_BUNDLED_PLUGINS_DIR = IS_DEV
		? path.resolve(Dirname, "..", "..", "..", "plugins")
		: path.join(process.resourcesPath ?? "", "plugins");
	if (!IS_DEV) {
		process.env.NODE_ENV = "production";
		const staticDir = path.join(process.resourcesPath ?? "", "web-dist");
		const hasStaticDir = fs.existsSync(path.join(staticDir, "index.html"));
		log("boot:local static dir", { staticDir, exists: hasStaticDir });
		if (hasStaticDir) {
			process.env.HYPERIDLE_STATIC_DIR = staticDir;
		}
	}
	log("boot:local starting server", {
		DATABASE_URL: dbPath,
		HYPERIDLE_STATIC_DIR: process.env.HYPERIDLE_STATIC_DIR ?? "(unset)",
		HYPERIDLE_BUNDLED_PLUGINS_DIR: process.env.HYPERIDLE_BUNDLED_PLUGINS_DIR,
	});

	let handle: Awaited<ReturnType<typeof startServer>>;
	try {
		handle = await startServer(IS_DEV ? 3001 : 0, app.getVersion());
	} catch (err) {
		log("boot:local server start FAILED", {
			error: (err as Error).message,
			stack: (err as Error).stack,
		});
		await showStartupError("Server failed to start.", (err as Error).message, ctx.logDir);
		return;
	}
	const port = getPort(handle);
	log("boot:local server listening", { port });

	log("boot:local preload", { preloadPath: PRELOAD_PATH, exists: fs.existsSync(PRELOAD_PATH) });
	const appUrl = IS_DEV ? "http://localhost:5173" : `http://127.0.0.1:${port}`;

	// Opened at Mac login: the server starts with no window; the menu bar icon opens one.
	const startedAtLogin = app.isPackaged && app.getLoginItemSettings().wasOpenedAtLogin;

	const newWindow = (): BrowserWindow => {
		const state = loadClientConfig(ctx.configPath).windowState;
		const win = new BrowserWindow({
			x: state.x,
			y: state.y,
			width: state.width,
			height: state.height,
			titleBarStyle: "hiddenInset",
			trafficLightPosition: { x: 12, y: 11 },
			backgroundColor: paperCanvas(),
			webPreferences: {
				preload: PRELOAD_PATH,
				contextIsolation: true,
				sandbox: true,
				additionalArguments: windowArguments(apiKey),
			},
			show: false,
		});
		guardContents(win.webContents, appUrl, (url) => void shell.openExternal(url));
		win.show();
		if (state.isMaximized) win.maximize();
		if (state.isFullScreen) win.setFullScreen(true);
		if (IS_DEV) win.webContents.openDevTools({ mode: "detach" });
		win.webContents.on("did-fail-load", (_event, errorCode, errorDescription, validatedURL) => {
			log("renderer did-fail-load", { errorCode, errorDescription, validatedURL });
		});
		win.webContents.on("render-process-gone", (_event, details) => {
			log("renderer process gone", { reason: details.reason, exitCode: details.exitCode });
		});
		win.webContents.on("console-message", (_event, level, message, line, sourceId) => {
			if (level >= 2) {
				log("renderer console", { level: level === 2 ? "warn" : "error", message, line, sourceId });
			}
		});
		bindWindowStatePersistence(win, ctx.configPath);
		return win;
	};

	// The splash shows while the server warms up, then the same window loads the app.
	const bootWindow = startedAtLogin ? null : newWindow();
	if (bootWindow) {
		bootWindow.loadFile(path.join(Dirname, "splash.html"));
		void bootWindow.webContents.executeJavaScript(
			'window.updateStatus && window.updateStatus("Starting server...")',
		);
	}

	log("boot:local waiting for health check", { port, timeoutMs: 30_000 });
	try {
		await waitForHealth(port, 30_000);
	} catch {
		log("boot:local health check FAILED — server did not respond within 30s");
		await showStartupError(
			"Server not responding.",
			"The server did not start within 30 seconds.",
			ctx.logDir,
		);
		return;
	}
	log("boot:local health check passed");

	const stopRunner = forkRunner(`http://127.0.0.1:${port}`, apiKey, ctx.userDataDir, ctx.logDir);

	if (bootWindow && !bootWindow.isDestroyed()) {
		log("boot:local loading app", { appUrl });
		bootWindow.loadURL(appUrl);
	}
	if (startedAtLogin) app.dock?.hide();

	const createAppWindow = (): void => {
		newWindow().loadURL(appUrl);
	};

	registerCommonIpcHandlers(ctx);
	registerFolderHandlers({
		serverUrl: `http://127.0.0.1:${port}`,
		personKey: apiKey,
	});

	const menuTemplate = buildAppMenuTemplate({
		isDev: IS_DEV,
		logDir: ctx.logDir,
		dataDir: ctx.userDataDir,
		version: app.getVersion(),
		platform: process.platform,
	});
	Menu.setApplicationMenu(Menu.buildFromTemplate(menuTemplate));

	// Tray icon stays visible the whole time the server runs.
	const trayIcon = createTrayIcon();
	const tray = new Tray(trayIcon);
	tray.setToolTip("HyperIdle");

	const reopen = makeReopenWindowHandler(createAppWindow);
	reopenHandler = reopen;

	let stopping = false;
	const stopServer = (): void => {
		if (stopping) return;
		stopping = true;
		void Promise.resolve(stopRunner?.()).then(() => stopLocalServer(handle, logRotator));
	};

	tray.setContextMenu(
		Menu.buildFromTemplate([
			{ label: "HyperIdle is running", enabled: false },
			{ label: "Open HyperIdle", click: reopen },
			{ type: "separator" },
			{ label: "Stop HyperIdle", click: stopServer },
		]),
	);
	tray.on("double-click", reopen);

	// Cmd+Q hides the dock and closes windows; process keeps running.
	let systemShuttingDown = false;
	app.on(
		"before-quit",
		makeLocalBeforeQuitHandler(
			(): void => {
				for (const win of BrowserWindow.getAllWindows()) win.close();
				app.dock?.hide();
			},
			() => systemShuttingDown,
		),
	);

	app.on("activate", reopen);

	// Electron turns SIGTERM into a quit, which the handler above keeps from ending the server.
	process.on("SIGTERM", stopServer);

	// Logout or shutdown: let the quit through so macOS does not cancel it.
	powerMonitor.on("shutdown", (): void => {
		systemShuttingDown = true;
	});

	// Register as a login item the first time this packaged build starts.
	if (shouldRegisterLoginItem(clientConfig, app.isPackaged)) {
		app.setLoginItemSettings({ openAtLogin: true });
		saveClientConfig(ctx.configPath, { loginItemSet: true });
	}

	log("boot:local complete", { port, appUrl });
}

async function bootSharedMode(ctx: BootContext, serverUrl: string): Promise<void> {
	const clientConfig = loadClientConfig(ctx.configPath);
	const startedAtLogin = app.isPackaged && app.getLoginItemSettings().wasOpenedAtLogin;

	const newWindow = (): BrowserWindow => {
		const state = loadClientConfig(ctx.configPath).windowState;
		const win = new BrowserWindow({
			x: state.x,
			y: state.y,
			width: state.width,
			height: state.height,
			titleBarStyle: "hiddenInset",
			trafficLightPosition: { x: 12, y: 11 },
			backgroundColor: paperCanvas(),
			webPreferences: {
				preload: PRELOAD_PATH,
				contextIsolation: true,
				sandbox: true,
				// The person's own key, handed back at joining: every request is them.
				additionalArguments: windowArguments(readPersonKey(ctx.credentialsPath) ?? ""),
			},
			show: false,
		});
		guardContents(win.webContents, serverUrl, (url) => void shell.openExternal(url));
		win.show();
		if (state.isMaximized) win.maximize();
		if (state.isFullScreen) win.setFullScreen(true);
		bindWindowStatePersistence(win, ctx.configPath);
		return win;
	};

	let bootWindow: BrowserWindow | null = null;
	if (!startedAtLogin) {
		bootWindow = newWindow();
		const splashPath = path.join(Dirname, "splash.html");
		bootWindow.loadFile(splashPath);
		void bootWindow.webContents.executeJavaScript(
			'window.updateStatus && window.updateStatus("Connecting to remote server...")',
		);
	} else {
		app.dock?.hide();
	}

	try {
		await waitForRemoteHealth(serverUrl, 30_000, app.getVersion());
	} catch (err) {
		const isVersionMismatch = err instanceof Error && err.message.startsWith("Please update");
		await showStartupError(
			isVersionMismatch ? "Version mismatch." : "Remote server not responding.",
			err instanceof Error ? err.message : `Could not connect to ${serverUrl} within 30 seconds.`,
			ctx.logDir,
		);
		return;
	}

	if (bootWindow && !bootWindow.isDestroyed()) bootWindow.loadURL(serverUrl);

	const sharedPersonKey = readPersonKey(ctx.credentialsPath);
	const stopRunner = sharedPersonKey
		? forkRunner(serverUrl, sharedPersonKey, ctx.userDataDir, ctx.logDir)
		: null;

	const createAppWindow = (): void => {
		newWindow().loadURL(serverUrl);
	};
	const reopen = makeReopenWindowHandler(createAppWindow);
	reopenHandler = reopen;

	// Tray icon stays visible the whole time the runner runs.
	const trayIcon = createTrayIcon();
	const tray = new Tray(trayIcon);
	tray.setToolTip("HyperIdle");

	let stopping = false;
	const stopAll = (): void => {
		if (stopping) return;
		stopping = true;
		void Promise.resolve(stopRunner?.()).then(() => {
			logRotator?.detach();
			app.exit(0);
		});
	};

	tray.setContextMenu(
		Menu.buildFromTemplate([
			{ label: "HyperIdle is running", enabled: false },
			{ label: "Open HyperIdle", click: reopen },
			{ type: "separator" },
			{ label: "Stop HyperIdle", click: stopAll },
		]),
	);
	tray.on("double-click", reopen);

	let systemShuttingDown = false;
	app.on(
		"before-quit",
		makeLocalBeforeQuitHandler(
			(): void => {
				for (const win of BrowserWindow.getAllWindows()) win.close();
				app.dock?.hide();
			},
			() => systemShuttingDown,
		),
	);
	app.on("activate", reopen);
	process.on("SIGTERM", stopAll);
	powerMonitor.on("shutdown", (): void => {
		systemShuttingDown = true;
	});

	registerCommonIpcHandlers(ctx);
	registerFolderHandlers({ serverUrl, credentialsPath: ctx.credentialsPath });

	const menuTemplate = buildAppMenuTemplate({
		isDev: IS_DEV,
		logDir: ctx.logDir,
		dataDir: ctx.userDataDir,
		version: app.getVersion(),
		platform: process.platform,
	});
	Menu.setApplicationMenu(Menu.buildFromTemplate(menuTemplate));

	if (shouldRegisterLoginItem(clientConfig, app.isPackaged)) {
		app.setLoginItemSettings({ openAtLogin: true });
		saveClientConfig(ctx.configPath, { loginItemSet: true });
	}

	log("boot:shared complete", { serverUrl });
}

export async function startApp(): Promise<void> {
	await app.whenReady();

	// Enrich PATH from the login shell so the runner finds agent programs in
	// /opt/homebrew/bin, ~/.local/bin etc. when started from Finder or at login.
	const shellPath = await resolveShellPath();
	if (shellPath) {
		process.env.PATH = shellPath;
	}

	const userDataDir = app.getPath("userData");
	const logDir = app.getPath("logs");
	const secretsPath = path.join(userDataDir, "secrets.json");
	const windowStatePath = path.join(userDataDir, "window-state.json");
	const configPath = path.join(userDataDir, "config.json");
	const credentialsPath = path.join(userDataDir, "credentials.json");

	// Initialize log rotation early so server output is captured from the start
	fs.mkdirSync(logDir, { recursive: true });
	logRotator = createLogRotator(logDir);
	logRotator.attach();

	log("startApp", {
		userDataDir,
		logDir,
		logFile: logRotator.logPath,
		isDev: IS_DEV,
		electronVersion: process.versions.electron,
		nodeVersion: process.versions.node,
		platform: process.platform,
		arch: process.arch,
	});

	migrateWindowState(windowStatePath, configPath);

	const clientConfig = loadClientConfig(configPath);
	log("startApp config", { backendMode: clientConfig.backendMode ?? "local (default)" });
	const ctx: BootContext = { userDataDir, logDir, configPath, credentialsPath };

	if (clientConfig.backendMode === "shared") {
		const serverUrl = clientConfig.serverUrl;
		if (!serverUrl) {
			log("startApp shared mode FAILED — no serverUrl configured");
			await showStartupError(
				"Shared mode requires a server URL.",
				`Set serverUrl in ${configPath}, or delete that file to start over on this computer.`,
				logDir,
			);
			return;
		}
		log("startApp booting shared mode", { serverUrl });
		await bootSharedMode(ctx, serverUrl);
	} else {
		const apiKey = readOrGenerateApiKey(secretsPath);
		log("startApp booting local mode");
		await bootLocalMode(ctx, apiKey);
	}

	void startAutoUpdater();
}
