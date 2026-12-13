import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// ---------------------------------------------------------------------------
// Mock electron APIs — factories must NOT reference outer variables
// (vi.mock is hoisted to the top of the file by Vitest)
// ---------------------------------------------------------------------------

vi.mock("electron", () => ({
	app: {
		requestSingleInstanceLock: vi.fn(() => true),
		whenReady: vi.fn(() => Promise.resolve()),
		quit: vi.fn(),
		exit: vi.fn(),
		getPath: vi.fn((name: string) => {
			const map: Record<string, string> = {
				userData: "/tmp/test-userdata",
				logs: "/tmp/test-logs",
			};
			return map[name] ?? `/tmp/test-${name}`;
		}),
		getVersion: vi.fn(() => "1.0.0-test"),
		on: vi.fn(),
		setName: vi.fn(),
		setPath: vi.fn(),
		name: "HyperIdle",
		isPackaged: false,
		dock: {
			hide: vi.fn(),
			show: vi.fn(),
		},
		getLoginItemSettings: vi.fn(() => ({ wasOpenedAtLogin: false })),
		setLoginItemSettings: vi.fn(),
	},
	BrowserWindow: Object.assign(
		vi.fn(
			class {
				loadFile = vi.fn();
				loadURL = vi.fn();
				isMinimized = vi.fn(() => false);
				isDestroyed = vi.fn(() => false);
				restore = vi.fn();
				focus = vi.fn();
				on = vi.fn();
				getBounds = vi.fn(() => ({ x: 0, y: 0, width: 1280, height: 800 }));
				isMaximized = vi.fn(() => false);
				isFullScreen = vi.fn(() => false);
				maximize = vi.fn();
				setFullScreen = vi.fn();
				show = vi.fn();
				webContents = {
					executeJavaScript: vi.fn(() => Promise.resolve()),
					send: vi.fn(),
					on: vi.fn(),
					setWindowOpenHandler: vi.fn(),
					session: {
						setPermissionRequestHandler: vi.fn(),
						setPermissionCheckHandler: vi.fn(),
					},
				};
			},
		),
		{ getAllWindows: vi.fn(() => []) },
	),
	dialog: {
		showMessageBox: vi.fn().mockResolvedValue({ response: 1 }),
		showErrorBox: vi.fn(),
	},
	shell: {
		openPath: vi.fn(),
		showItemInFolder: vi.fn(),
	},
	Menu: {
		buildFromTemplate: vi.fn(),
		setApplicationMenu: vi.fn(),
	},
	nativeImage: { createFromPath: vi.fn(() => ({ setTemplateImage: vi.fn() })) },
	nativeTheme: { shouldUseDarkColors: false },
	powerMonitor: { on: vi.fn() },
	Tray: vi.fn(
		class {
			setToolTip = vi.fn();
			setContextMenu = vi.fn();
			on = vi.fn();
		},
	),
	utilityProcess: { fork: vi.fn(() => ({ on: vi.fn(), once: vi.fn() })) },
	screen: {
		getPrimaryDisplay: vi.fn(() => ({
			bounds: { x: 0, y: 0, width: 1920, height: 1080 },
		})),
	},
	ipcMain: {
		handle: vi.fn(),
		on: vi.fn(),
		removeHandler: vi.fn(),
	},
	safeStorage: {
		isEncryptionAvailable: vi.fn(() => true),
	},
}));

vi.mock("../src/boot-server.js", () => ({
	startServer: vi.fn(() => ({
		httpServer: { address: () => ({ port: 3456 }), close: vi.fn() },
		dispose: vi.fn(),
	})),
	getPort: vi.fn(() => 3456),
	waitForHealth: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("../src/migrate.js", () => ({
	runMigrations: vi.fn(() => ({ applied: 0, schemaVersion: 1 })),
	resolveMigrationsFolder: vi.fn(() => "/tmp/drizzle"),
}));

vi.mock("../src/log-rotation.js", () => ({
	createLogRotator: vi.fn(() => ({
		logPath: "/tmp/test-logs/server.log",
		attach: vi.fn(),
		detach: vi.fn(),
		writeSync: vi.fn(),
	})),
}));

vi.mock("../src/app-menu.js", () => ({
	buildAppMenuTemplate: vi.fn(() => ({})),
}));

vi.mock("../src/safe-credentials.js", () => ({
	keepPersonKey: vi.fn(() => true),
	readPersonKey: vi.fn(() => null),
}));

vi.mock("../src/shell-path.js", () => ({
	resolveShellPath: vi.fn(),
}));

vi.mock("../src/client-config.js", () => ({
	loadClientConfig: vi.fn(() => ({
		backendMode: null,
		serverUrl: null,
		windowState: {
			x: undefined,
			y: undefined,
			width: 1280,
			height: 800,
			isMaximized: false,
			isFullScreen: false,
		},
	})),
	saveClientConfig: vi.fn(),
	migrateWindowState: vi.fn(),
	DEFAULTS: {
		backendMode: null,
		serverUrl: null,
		windowState: { width: 1280, height: 800, isMaximized: false, isFullScreen: false },
	},
}));

import { app, utilityProcess } from "electron";
import { loadClientConfig } from "../src/client-config.js";
// ---------------------------------------------------------------------------
// Import functions under test
// ---------------------------------------------------------------------------
import {
	checkSingleInstanceLock,
	getBeforeQuitHandler,
	makeLocalBeforeQuitHandler,
	makeReopenWindowHandler,
	nameTheApp,
	readOrGenerateApiKey,
	resolveDataDir,
	shouldRegisterLoginItem,
	startApp,
	waitForRemoteHealth,
} from "../src/main.js";
import { readPersonKey } from "../src/safe-credentials.js";
import { resolveShellPath } from "../src/shell-path.js";

let tmpDir: string;

beforeEach(() => {
	tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "hyperidle-maintest-"));
	vi.clearAllMocks();
});

afterEach(() => {
	fs.rmSync(tmpDir, { recursive: true, force: true });
});

describe("desktop startup", () => {
	const finderPath = "/usr/bin:/bin:/usr/sbin:/sbin";
	const loginPath = `/opt/homebrew/bin:/Users/test/.local/bin:${finderPath}`;

	it.each([
		{ shellPath: loginPath, runnerPath: loginPath },
		{ shellPath: undefined, runnerPath: finderPath },
	])("forks the runner with PATH=$runnerPath", async ({ shellPath, runnerPath }) => {
		const config = {
			...loadClientConfig(""),
			backendMode: "shared" as const,
			serverUrl: "https://server.test",
		};
		const getPath = vi.spyOn(app, "getPath").mockReturnValue(tmpDir);
		vi.mocked(loadClientConfig).mockReturnValueOnce(config).mockReturnValueOnce(config);
		vi.mocked(readPersonKey).mockReturnValue("test-key");
		vi.mocked(resolveShellPath).mockResolvedValueOnce(shellPath);
		vi.stubEnv("PATH", finderPath);
		vi.stubGlobal(
			"fetch",
			vi.fn().mockResolvedValue({ ok: true, json: vi.fn().mockResolvedValue({}) }),
		);
		const existingSignalHandlers = new Set(process.listeners("SIGTERM"));

		try {
			await startApp();

			expect(resolveShellPath).toHaveBeenCalledOnce();
			expect(utilityProcess.fork).toHaveBeenCalledExactlyOnceWith(
				expect.any(String),
				[],
				expect.objectContaining({ env: expect.objectContaining({ PATH: runnerPath }) }),
			);
		} finally {
			for (const handler of process.listeners("SIGTERM")) {
				if (!existingSignalHandlers.has(handler)) process.off("SIGTERM", handler);
			}
			getPath.mockRestore();
			vi.mocked(readPersonKey).mockReturnValue(null);
			vi.unstubAllEnvs();
			vi.unstubAllGlobals();
		}
	});
});

// ---------------------------------------------------------------------------
describe("resolveDataDir", () => {
	it("returns userData + /hyperidle-pg", () => {
		const result = resolveDataDir("/custom/userdata");
		expect(result).toBe("/custom/userdata/hyperidle-pg");
	});

	it("returns an absolute path", () => {
		const result = resolveDataDir("/some/path");
		expect(path.isAbsolute(result)).toBe(true);
	});
});

describe("readOrGenerateApiKey", () => {
	it("creates secrets.json when it does not exist and returns a hex key", () => {
		const secretsPath = path.join(tmpDir, "secrets.json");
		const key = readOrGenerateApiKey(secretsPath);

		expect(typeof key).toBe("string");
		expect(key.length).toBe(64); // 32 bytes → 64 hex chars
		expect(key).toMatch(/^[0-9a-f]{64}$/);
		expect(fs.existsSync(secretsPath)).toBe(true);
	});

	it("creates secrets.json with mode 0o600", () => {
		const secretsPath = path.join(tmpDir, "secrets.json");
		readOrGenerateApiKey(secretsPath);
		const stat = fs.statSync(secretsPath);
		// Check the file permissions (mode & 0o777 to mask type bits)
		expect(stat.mode & 0o777).toBe(0o600);
	});

	it("returns the same key on subsequent calls (reads existing secrets.json)", () => {
		const secretsPath = path.join(tmpDir, "secrets.json");
		const key1 = readOrGenerateApiKey(secretsPath);
		const key2 = readOrGenerateApiKey(secretsPath);
		expect(key1).toBe(key2);
	});

	it("reads an existing key without overwriting it", () => {
		const secretsPath = path.join(tmpDir, "secrets.json");
		const existingKey = "a".repeat(64);
		fs.writeFileSync(secretsPath, JSON.stringify({ apiKey: existingKey }), { mode: 0o600 });

		const key = readOrGenerateApiKey(secretsPath);
		expect(key).toBe(existingKey);
	});

	it("generates a new key if secrets.json is corrupt", () => {
		const secretsPath = path.join(tmpDir, "secrets.json");
		fs.writeFileSync(secretsPath, "NOTJSON", { mode: 0o600 });

		const key = readOrGenerateApiKey(secretsPath);
		expect(typeof key).toBe("string");
		expect(key.length).toBe(64);
	});
});

describe("checkSingleInstanceLock", () => {
	it("calls app.quit() when requestSingleInstanceLock returns false", async () => {
		const { app } = await import("electron");
		(app.requestSingleInstanceLock as ReturnType<typeof vi.fn>).mockReturnValueOnce(false);

		checkSingleInstanceLock();

		expect(app.quit).toHaveBeenCalled();
	});

	it("does not call app.quit() when requestSingleInstanceLock returns true", async () => {
		const { app } = await import("electron");
		(app.requestSingleInstanceLock as ReturnType<typeof vi.fn>).mockReturnValueOnce(true);

		checkSingleInstanceLock();

		expect(app.quit).not.toHaveBeenCalled();
	});

	it("returns false when lock is not obtained", async () => {
		const { app } = await import("electron");
		(app.requestSingleInstanceLock as ReturnType<typeof vi.fn>).mockReturnValueOnce(false);

		const result = checkSingleInstanceLock();
		expect(result).toBe(false);
	});

	it("returns true when lock is obtained", async () => {
		const { app } = await import("electron");
		(app.requestSingleInstanceLock as ReturnType<typeof vi.fn>).mockReturnValueOnce(true);

		const result = checkSingleInstanceLock();
		expect(result).toBe(true);
	});
});

describe("getBeforeQuitHandler", () => {
	it("calls dispose on the server handle when invoked", () => {
		const mockDispose = vi.fn();
		const mockDetach = vi.fn();
		const mockHandle = {
			httpServer: { address: (): { port: number } => ({ port: 3456 }), close: vi.fn() },
			dispose: mockDispose,
		};
		const mockRotator = {
			logPath: "/tmp/server.log",
			attach: vi.fn(),
			detach: mockDetach,
			writeSync: vi.fn(),
		};

		const handler = getBeforeQuitHandler(mockHandle, mockRotator);
		handler();

		expect(mockDispose).toHaveBeenCalledOnce();
	});

	it("calls detach on the log rotator when invoked", () => {
		const mockDispose = vi.fn();
		const mockDetach = vi.fn();
		const mockHandle = {
			httpServer: { address: (): { port: number } => ({ port: 3456 }), close: vi.fn() },
			dispose: mockDispose,
		};
		const mockRotator = {
			logPath: "/tmp/server.log",
			attach: vi.fn(),
			detach: mockDetach,
			writeSync: vi.fn(),
		};

		const handler = getBeforeQuitHandler(mockHandle, mockRotator);
		handler();

		expect(mockDetach).toHaveBeenCalledOnce();
	});

	it("handles null server handle gracefully without throwing", () => {
		const mockDetach = vi.fn();
		const mockRotator = {
			logPath: "/tmp/server.log",
			attach: vi.fn(),
			detach: mockDetach,
			writeSync: vi.fn(),
		};

		const handler = getBeforeQuitHandler(null, mockRotator);
		expect(() => handler()).not.toThrow();
		expect(mockDetach).toHaveBeenCalled();
	});

	it("handles null log rotator gracefully without throwing", () => {
		const mockDispose = vi.fn();
		const mockHandle = {
			httpServer: { address: (): { port: number } => ({ port: 3456 }), close: vi.fn() },
			dispose: mockDispose,
		};

		const handler = getBeforeQuitHandler(mockHandle, null);
		expect(() => handler()).not.toThrow();
		expect(mockDispose).toHaveBeenCalled();
	});
});

describe("waitForRemoteHealth", () => {
	it("resolves when the remote server responds 200", async () => {
		// Use a real HTTP server to verify
		const mockFetch = vi.fn().mockResolvedValue({ ok: true, status: 200 });
		vi.stubGlobal("fetch", mockFetch);

		await expect(waitForRemoteHealth("http://remote-server:3001", 5000)).resolves.toBeUndefined();

		expect(mockFetch).toHaveBeenCalledWith("http://remote-server:3001/api/health");
		vi.unstubAllGlobals();
	});

	it("throws when remote server never responds within timeout", async () => {
		const mockFetch = vi.fn().mockRejectedValue(new Error("Connection refused"));
		vi.stubGlobal("fetch", mockFetch);

		await expect(waitForRemoteHealth("http://remote-server:3001", 150)).rejects.toThrow(
			"Remote health check failed",
		);
		vi.unstubAllGlobals();
	});

	it("strips trailing slash from serverUrl before appending /api/health", async () => {
		const mockFetch = vi.fn().mockResolvedValue({ ok: true, status: 200 });
		vi.stubGlobal("fetch", mockFetch);

		await waitForRemoteHealth("http://remote-server:3001/", 5000);

		expect(mockFetch).toHaveBeenCalledWith("http://remote-server:3001/api/health");
		vi.unstubAllGlobals();
	});
});

describe("nameTheApp", () => {
	it("names the app HyperIdle and keeps its data and logs where they are", async () => {
		const { app } = await import("electron");
		const order: string[] = [];
		vi.mocked(app.setName).mockImplementation((name) => {
			order.push(`name ${name}`);
		});
		vi.mocked(app.setPath).mockImplementation((name, to) => {
			order.push(`${name} ${to}`);
		});

		nameTheApp();

		expect(order).toEqual(["name HyperIdle", "userData /tmp/test-userdata", "logs /tmp/test-logs"]);
	});
});

describe("makeLocalBeforeQuitHandler", () => {
	it.each([
		{ when: "the user quits", systemShutdown: false, kept: true },
		{ when: "the Mac logs out or shuts down", systemShutdown: true, kept: false },
	])("$when: keeps running = $kept", ({ systemShutdown, kept }) => {
		const onHide = vi.fn();
		const handler = makeLocalBeforeQuitHandler(onHide, () => systemShutdown);
		const event = { preventDefault: vi.fn() };
		handler(event);
		expect(event.preventDefault).toHaveBeenCalledTimes(kept ? 1 : 0);
		expect(onHide).toHaveBeenCalledTimes(kept ? 1 : 0);
	});
});

describe("shouldRegisterLoginItem", () => {
	it("returns false when not packaged", () => {
		expect(shouldRegisterLoginItem({ loginItemSet: undefined }, false)).toBe(false);
	});

	it("returns false when login item was already set", () => {
		expect(shouldRegisterLoginItem({ loginItemSet: true }, true)).toBe(false);
	});

	it("returns true on first packaged run", () => {
		expect(shouldRegisterLoginItem({ loginItemSet: undefined }, true)).toBe(true);
	});

	it("returns true when loginItemSet is false", () => {
		expect(shouldRegisterLoginItem({ loginItemSet: false }, true)).toBe(true);
	});
});

describe("makeReopenWindowHandler", () => {
	it("calls createWindow when no windows exist", async () => {
		const { BrowserWindow, app } = await import("electron");
		vi.mocked(BrowserWindow.getAllWindows).mockReturnValueOnce([]);
		const createWindow = vi.fn();
		const handler = makeReopenWindowHandler(createWindow);
		handler();
		expect(createWindow).toHaveBeenCalledOnce();
		expect(app.dock.show).toHaveBeenCalled();
	});

	it("focuses the existing window and does not call createWindow", async () => {
		const { BrowserWindow } = await import("electron");
		const mockWin = {
			isDestroyed: vi.fn(() => false),
			isMinimized: vi.fn(() => false),
			restore: vi.fn(),
			show: vi.fn(),
			focus: vi.fn(),
			on: vi.fn(),
			loadFile: vi.fn(),
			loadURL: vi.fn(),
			getBounds: vi.fn(() => ({ x: 0, y: 0, width: 1280, height: 800 })),
			isMaximized: vi.fn(() => false),
			isFullScreen: vi.fn(() => false),
			maximize: vi.fn(),
			setFullScreen: vi.fn(),
			webContents: { executeJavaScript: vi.fn(() => Promise.resolve()), send: vi.fn() },
		};
		vi.mocked(BrowserWindow.getAllWindows).mockReturnValueOnce([mockWin] as unknown as Awaited<
			ReturnType<typeof BrowserWindow.getAllWindows>
		>);

		const createWindow = vi.fn();
		const handler = makeReopenWindowHandler(createWindow);
		handler();
		expect(createWindow).not.toHaveBeenCalled();
		expect(mockWin.focus).toHaveBeenCalled();
	});
});
