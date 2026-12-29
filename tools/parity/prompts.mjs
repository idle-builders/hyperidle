// Records what an agent reads in the old app for the cases in prompts-cases.mjs: the old
// runner acts on inbox rows against a scripted server, then runs what it queued with a
// program that only remembers what it was sent.
//   tools/parity/record-prompts.sh <old checkout, npm packages installed>    (Node 24 on PATH)
import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { pathToFileURL } from "node:url";
import { temporaryFolder } from "./programs.mjs";
import { cases } from "./prompts-cases.mjs";

const [old, out] = process.argv.slice(2).map((arg) => path.resolve(arg));
const load = (file) => import(pathToFileURL(path.join(old, file)).href);
const orchestration = "layers/agent-orchestration";

const temp = fs.realpathSync(temporaryFolder(path.join(os.tmpdir(), "hyperidle-prompts-")));
process.env.HOME = path.join(temp, "home");
process.env.GIT_CONFIG_NOSYSTEM = "1";
fs.mkdirSync(process.env.HOME);

const domain = await load("framework/domain-model/src/index.ts");
const { EventBus } = await load("framework/event-bus/src/index.ts");
const runnerDbs = await load("framework/runner-db/src/index.ts");
const requests = await load(`${orchestration}/session-requests/src/index.ts`);
const { actOnInboxRow } = await load(`${orchestration}/src/runner/inbox-work.ts`);
const runtime = await load(`${orchestration}/run-orchestration/src/runtime.ts`);
const { createProvisioner } = await load(`${orchestration}/run-orchestration/src/provisioner.ts`);
const { createContextAssembler } = await load(`${orchestration}/run-orchestration/src/context.ts`);
const { transitionRun } = await load(`${orchestration}/run-orchestration/src/transition-run.ts`);
const { recordReviewSession } = await load(
	`${orchestration}/run-orchestration/src/review-sessions.ts`,
);
const { buildToolRegistry } = await load(`${orchestration}/tool-handlers/src/tool-registry.ts`);
const { createMcpSession } = await load(
	"layers/agent-execution/harness-registry/src/mcp/mcp-bridge.ts",
);

// The same list, in the same order, as applications/runner/src/index.ts builds it.
const { returnStatusTool } = await load(
	"layers/agent-execution/harness-registry/src/return-status-tool.ts",
);
const returnStatus = returnStatusTool.forRegistry({ get: () => undefined });
const catalog = Object.values({
	...domain.DOCUMENT_ACTIONS,
	...domain.TASK_ACTIONS,
	...domain.THREAD_ACTIONS,
	...domain.USER_ACTIONS,
	...domain.PLATFORM_ACTIONS,
}).map((decl) => ({
	name: decl.name,
	description: decl.sentence,
	inputSchema: decl.input,
	handler: async () => ({ success: true, data: {} }),
}));

/** The tool list as a program reads it from the old bridge. */
async function toolList() {
	// Every run also gets its own tool for asking whether it may stop.
	const registry = buildToolRegistry(catalog, {}, { extraTools: [returnStatus] });
	const session = createMcpSession({ sessionId: "parity", registry });
	const send = async (body, client) => {
		const response = await session.handleRequest(
			new Request("http://bridge/mcp", {
				method: "POST",
				headers: {
					"content-type": "application/json",
					accept: "application/json, text/event-stream",
					...(client ? { "mcp-session-id": client } : {}),
				},
				body: JSON.stringify({ jsonrpc: "2.0", ...body }),
			}),
		);
		const text = await response.text();
		const data = text.split("\n").find((line) => line.startsWith("data: "));
		return { client: response.headers.get("mcp-session-id"), body: data && JSON.parse(data.slice(6)) };
	};
	const hello = await send({
		id: 1,
		method: "initialize",
		params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "p", version: "1" } },
	});
	await send({ method: "notifications/initialized" }, hello.client);
	const list = await send({ id: 2, method: "tools/list" }, hello.client);
	await session.close();
	return list.body.result.tools.map(({ name, description, inputSchema }) => ({
		name,
		description,
		inputSchema,
	}));
}

/** Everything in a working folder but what other packages own: `.git` and the program's settings. */
function snapshot(folder) {
	const skip = new Set([".git", ".mcp.json", ".codex", ".claude/settings.json", ".claude/return-check.sh"]);
	const files = [];
	const walk = (dir) => {
		for (const name of fs.readdirSync(path.join(folder, dir)).sort()) {
			const relative = dir ? `${dir}/${name}` : name;
			if (skip.has(relative)) continue;
			const stat = fs.lstatSync(path.join(folder, relative));
			const mode = (stat.mode & 0o777).toString(8);
			if (stat.isDirectory()) {
				files.push({ path: `${relative}/` });
				walk(relative);
			} else {
				files.push({ path: relative, mode, body: fs.readFileSync(path.join(folder, relative), "utf8") });
			}
		}
	};
	walk("");
	return files;
}

async function record(scenario) {
	const root = path.join(temp, scenario.name);
	const spaces = path.join(root, "spaces");
	fs.mkdirSync(spaces, { recursive: true });
	process.env.HYPERIDLE_SPACES_DIR = spaces;
	const handle = await runnerDbs.createAndMigrateRunnerDb(path.join(root, "db"));
	const db = handle.db;
	const eventBus = new EventBus();

	let step;
	let door = [];
	const reply = (action, args) => {
		if (action === "search_documents") {
			return args.forSession ? (scenario.documents ?? []) : scenario.persona ? [{ body: scenario.persona }] : [];
		}
		if (action === "open_thread") return scenario.threads?.[args.id];
		if (action === "open_task") return { ...scenario.tasks?.[args.id], ...step.tasks?.[args.id] };
		if (action === "search_tasks") return scenario.threadTasks?.[args.threadId] ?? [];
		if (action === "search_sessions") {
			const handoverNotes = step.handover ?? scenario.handover;
			return handoverNotes === undefined ? [] : [{ handoverNotes }];
		}
		return {};
	};
	const coreDoor = {
		async call(_key, action, args) {
			const data = reply(action, args);
			door.push({ action, args, reply: data });
			return data === undefined
				? { ok: false, problems: [{ code: "not_found", message: "missing" }] }
				: { ok: true, data };
		},
	};

	const sessionIds = [];
	let run;
	const sent = (kind, text, sandboxPath) => {
		run = { kind, text, folder: path.relative(spaces, sandboxPath), files: snapshot(sandboxPath) };
		return { sessionId: "program" };
	};
	const adapter = {
		getCapabilities: () => ({ mcpSupport: true, returnEnforcement: "none" }),
		// The two words both real adapters put on a start (cli-harness-adapter, codex-app-server-adapter).
		startSession: async (config) =>
			sent("start", config.instruction?.trim() || "proceed", config.sandboxPath),
		resumeSession: async (_native, message, config) => sent("resume", message, config.sandboxPath),
		getNativeSessionId: () => (step.noProgramSession ? undefined : `program-${sessionIds.length}`),
		async *streamEvents() {},
		stopSession: async () => ({}),
	};

	const sessionRequests = {
		findSessionRequest: requests.findSessionRequest,
		listSessionRequests: requests.listSessionRequests,
		transitionSessionRequest: async (exec, transition) =>
			(await requests.transitionSessionRequest(exec, transition)) ?? undefined,
		abortSessionRun: async () => false,
		registerSessionRun: () => () => undefined,
	};
	const provisioner = createProvisioner({
		sessionRequests,
		observability: { summarizeToolArgs: () => "" },
		harnessRuntime: {
			enforcementRegistry: { register() {}, get: () => undefined, incrementForce() {}, unregister() {} },
			createReturnGate: () => ({ waiting: false, observe() {}, resumed() {} }),
			evaluateReturn: () => "returned",
			provisionReturnHook: async () => {},
			openMcpBridge: async () => ({ token: "token", url: "http://127.0.0.1:1/mcp" }),
			closeMcpBridge: async () => {},
		},
		toolProvider: {
			buildToolRegistry: (ctx) => buildToolRegistry(catalog, ctx, {}),
			toolsForRole: () => catalog,
			returnStatusToolForRegistry: () => undefined,
		},
		contextAssembly: createContextAssembler({
			filesystems: { startWatcher: () => ({ stop() {} }) },
		}),
	});
	const ports = {
		sessionRequests: {
			...sessionRequests,
			claimSessionRequest: requests.claimSessionRequest,
			releaseClaim: requests.releaseClaim,
			renewClaim: requests.renewClaim,
			requeueRun: requests.requeueRun,
		},
		sessionLifecycle: {
			transitionAgentRunLifecycle: (exec, bus, input) =>
				transitionRun(
					{ db: exec, eventBus: bus, ports: { sessionRequests } },
					{ target: "request", intent: "terminalize", ...input },
				),
			crashSession: async () => false,
		},
		sessionProvisioner: { admitSession: provisioner.admit, runSession: provisioner.run },
	};
	const deps = {
		db,
		eventBus,
		adapterPool: {
			select: () => ({
				id: "program",
				adapter,
				meta: { type: scenario.program ?? "claude-code", modelProviders: [], maxConcurrent: 5 },
			}),
			release() {},
			describeSelectFailure: () => "",
			isAtCapacity: () => false,
		},
		runtime: undefined,
		ports,
	};

	const self = { user: scenario.agent, inbox: [] };
	const steps = [];
	let lastRequest;
	for (step of scenario.steps) {
		for (const [file, body] of Object.entries(step.writes ?? {})) {
			const target = path.join(spaces, steps.at(-1).runs[0].folder, file);
			fs.mkdirSync(path.dirname(target), { recursive: true });
			fs.writeFileSync(target, body);
		}
		door = [];
		if (step.retry) {
			await requests.requeueRun(db, lastRequest, {
				backoffMs: 0,
				previousError: "transient crash",
			});
		} else {
			await actOnInboxRow(
				{ db, eventBus, door: coreDoor },
				{ key: "key", self },
				step.row,
			);
		}
		const queued = (await db.select().from(runnerDbs.schema.agentSessionRequests)).filter(
			(row) => row.status === "pending",
		);
		if (queued.length !== 1) throw new Error(`${scenario.name}: queued ${queued.length}`);
		const [request] = queued;
		lastRequest = request;
		run = undefined;
		await runtime.runSession(deps, { mode: "durable", request });
		if (!run) throw new Error(`${scenario.name}: nothing was started`);
		const session = (await requests.findSessionRequest(db, { by: "id", requestId: request.id }))
			.sessionId;
		sessionIds.push(session);
		if (step.files) {
			// The notes a program leaves are read once it has ended.
			for (const [file, body] of Object.entries(step.files)) {
				const target = path.join(spaces, run.folder, file);
				fs.mkdirSync(path.dirname(target), { recursive: true });
				fs.writeFileSync(target, body);
			}
		}
		if (step.asks) {
			await recordReviewSession(
				db,
				{ reviewMessageId: step.asks, sessionId: session },
				new Date().toISOString(),
			);
		}
		steps.push({
			row: step.row,
			retry: step.retry,
			writes: step.writes,
			files: step.files,
			asks: step.asks,
			noProgramSession: step.noProgramSession,
			door,
			request: {
				sourceKind: request.sourceKind,
				sourceId: request.sourceId,
				streamId: request.streamId,
				agentId: request.agentId,
				taskId: request.taskId,
				teamId: request.teamId,
				userId: request.userId,
				sourceCorrelationJson: request.sourceCorrelationJson,
				payload: request.payloadJson && JSON.parse(request.payloadJson),
			},
			session,
			runs: [run],
		});
	}
	await handle.close();

	let text = JSON.stringify({ name: scenario.name, agent: scenario.agent, steps }, null, "\t");
	sessionIds.forEach((id, index) => {
		text = text.replaceAll(id, `session-${index + 1}`);
	});
	text = text
		.replaceAll(spaces, "<spaces>")
		.replace(/(\\"assembled_at\\": \\")[^\\]+/g, "$1<now>");
	return `${text}\n`;
}

try {
	execFileSync("git", ["--version"]);
	fs.rmSync(out, { recursive: true, force: true });
	fs.mkdirSync(out, { recursive: true });
	fs.writeFileSync(path.join(out, "tools.json"), `${JSON.stringify(await toolList(), null, "\t")}\n`);
	for (const scenario of cases) {
		fs.writeFileSync(path.join(out, `${scenario.name}.json`), await record(scenario));
		process.stdout.write(`recorded ${scenario.name}\n`);
	}
} finally {
	fs.rmSync(temp, { recursive: true, force: true });
}
process.exit(0);
