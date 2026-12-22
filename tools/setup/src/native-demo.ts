import { lstat, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type {
	AnswerPayload,
	DocumentView,
	SendMessageInput,
	SendMessageOutput,
	TaskView,
	ThreadView,
	UserView,
	VerdictPayload,
} from "@hyperidle/domain-model";

const team = "Harbor Studio";
const email = "Your trial ends soon.";
const revisedEmail = "Your trial ends soon. Billing starts on day 10.";
const stagesFile = "demo-scenario.json";
const firstReviewKey = "native-demo-first-review";
const revisedReviewKey = "native-demo-revised-review";

interface Scenario {
	threadId: string;
	taskId: string;
	timingId: string;
	writerKey: string;
}

async function connect(profile: string) {
	const marker = await lstat(join(profile, "demo")).catch(() => null);
	const read = (name: string) => readFile(join(profile, name), "utf8");
	if (
		!marker?.isFile() ||
		marker.nlink !== 1 ||
		marker.uid !== process.getuid?.() ||
		(marker.mode & 0o077) !== 0 ||
		(await read("demo")).trim() !== "1"
	) {
		throw new Error("This command requires a private demo profile marker.");
	}
	const [connection, workspace, key] = await Promise.all([
		read("connection.json"),
		read("workspace-id"),
		read("key"),
	]);
	const { port, protocol, workspaceId } = JSON.parse(connection);
	if (
		protocol !== 1 ||
		workspaceId !== workspace.trim() ||
		!Number.isInteger(port) ||
		port < 1 ||
		port > 65535
	) {
		throw new Error("Invalid demo host connection.");
	}

	async function request(route: string, input: object, actorKey = key.trim()) {
		const response = await fetch(`http://127.0.0.1:${port}/api/${route}`, {
			method: "POST",
			headers: { "X-API-Key": actorKey, "Content-Type": "application/json" },
			body: JSON.stringify(input),
			signal: AbortSignal.timeout(15_000),
		});
		if (route === "start" && response.status === 409) {
			throw new Error("Demo seeding requires a fresh profile.");
		}
		const body = await response.json();
		if (!response.ok || body.ok === false) {
			throw new Error(`Demo ${route} failed (${response.status}): ${JSON.stringify(body)}`);
		}
		return body;
	}
	return {
		start: (input: object): Promise<{ threadId: string }> => request("start", input),
		async action<T>(name: string, input: object, actorKey?: string): Promise<T> {
			return (await request(`actions/${name}`, input, actorKey)).data;
		},
	};
}

type DemoHost = Awaited<ReturnType<typeof connect>>;

function send(host: DemoHost, threadId: string, input: SendMessageInput, key?: string) {
	return host.action<SendMessageOutput>("send_message", { threadId, ...input }, key);
}

export async function seedDemo(profile: string) {
	const host = await connect(profile);
	if (await lstat(join(profile, stagesFile)).catch(() => null)) {
		throw new Error("Demo seeding requires a fresh profile.");
	}
	const { threadId } = await host.start({ name: "Ada", company: team });
	const { user: ada } = await host.action<UserView>("open_user", {});
	const teamId = ada?.teams.find((membership) => membership.name === team)?.id;
	if (!(ada && teamId)) throw new Error("Demo bootstrap did not create the team.");

	const { user: sam } = await host.action<UserView>("edit_user", {
		kind: "human",
		name: "Sam",
		teams: [team],
	});
	const { user: writer } = await host.action<UserView>("edit_user", {
		kind: "ai",
		name: "Mira",
		role: "Writer",
		teams: [team],
	});
	const { user: researcher } = await host.action<UserView>("edit_user", {
		kind: "ai",
		name: "Rowan",
		role: "Researcher",
		teams: [team],
	});
	if (!(sam && writer && researcher)) {
		throw new Error("Demo bootstrap did not create the cast.");
	}

	const { key: writerKey } = await host.action<UserView>("edit_user", {
		id: writer.id,
		key: "new",
	});
	const { key: researcherKey } = await host.action<UserView>("edit_user", {
		id: researcher.id,
		key: "new",
	});
	if (!(writerKey && researcherKey)) throw new Error("Demo agent keys were not issued.");

	await host.action("adjust_thread", {
		id: threadId,
		title: "Trial reminder",
		members: [ada.id, sam.id, writer.id, researcher.id],
	});
	const { document } = await host.action<DocumentView>("edit_document", {
		title: "Trial reminder brief",
		body: "# Trial reminder\n\nThe trial lasts ten days. State when billing starts. Keep the email short.",
		scopeKind: "team",
		scopeId: teamId,
	});
	const { task } = await host.action<TaskView>("edit_task", {
		teamId,
		threadId,
		title: "Draft the trial reminder email",
		state: "accepted",
		ownerAgentId: writer.id,
		sourceDocumentId: document.id,
		doneWhen: [
			{ id: "billing", what: "Names the billing day", by: "review", state: "open", how: null },
		],
	});
	await host.action("edit_document", { id: document.id, parent: { kind: "task", id: task.id } });
	for (const title of ["Confirm the trial dates", "Draft the reminder copy"]) {
		await host.action("edit_task", { parentTaskId: task.id, title });
	}

	const topics =
		"start weekday,trial length,subject length,mobile preview,first-time reader,sender display name,welcome email split,plain text layout,no promo copy,translation room,time zone wording,plan label,help link,billing contact,cancel link,account email,workspace label,reply address,footer note,sign-off".split(
			",",
		);
	const history = [
		"We need a short note before the trial ends.",
		"Day 10 is the first billing day.",
		...topics.flatMap((topic) => [
			`Check ${topic} against the ten-day trial brief.`,
			`Checked ${topic}; ready once reminder timing is set.`,
		]),
	];
	for (const [index, message] of history.entries()) {
		await send(host, threadId, { text: message }, index % 2 ? researcherKey : undefined);
	}

	const { thread: tone } = await host.action<ThreadView>("adjust_thread", {
		title: "Help center voice",
		members: [ada.id, researcher.id],
	});
	await send(
		host,
		tone.id,
		{
			questionnaire: {
				title: "Tone",
				question: "Which tone should the help center use?",
				options: ["Friendly", "Formal"],
			},
		},
		researcherKey,
	);
	const { message: timing } = await send(
		host,
		threadId,
		{
			questionnaire: {
				title: "Reminder timing",
				question: "When should we remind the customer?",
				options: ["Day 7", "Day 9"],
			},
		},
		writerKey,
	);

	const scenario: Scenario = { threadId, taskId: task.id, timingId: timing.id, writerKey };
	await writeFile(join(profile, stagesFile), JSON.stringify(scenario), { mode: 0o600, flag: "wx" });
	process.stdout.write("Demo ready. Answer Day 7 in Trial reminder, then advance.\n");
}

function postReview(host: DemoHost, scenario: Scenario, previousReviewId?: string) {
	return send(
		host,
		scenario.threadId,
		{
			clientKey: previousReviewId ? revisedReviewKey : firstReviewKey,
			review: {
				taskId: scenario.taskId,
				title: previousReviewId ? "Revised trial reminder" : "Trial reminder",
				reasoning: ["Send on Day 7."],
				parts: [
					{
						kind: "text",
						id: "copy",
						label: "Email",
						title: "Reminder",
						body: previousReviewId ? revisedEmail : email,
					},
				],
				...(previousReviewId ? { previousReviewId, changed: ["Added the billing day."] } : {}),
			},
		},
		scenario.writerKey,
	);
}

export async function advanceDemo(profile: string) {
	const host = await connect(profile);
	const scenario: Scenario = JSON.parse(await readFile(join(profile, stagesFile), "utf8"));
	const { messages } = await host.action<ThreadView>("open_thread", { id: scenario.threadId });
	const { task } = await host.action<TaskView>("open_task", { id: scenario.taskId });
	const first = messages.find(
		(message) => message.type === "review" && message.clientKey === firstReviewKey,
	);
	const revised = messages.find(
		(message) => message.type === "review" && message.clientKey === revisedReviewKey,
	);
	const verdict = (reviewId: string, decision: string) =>
		messages.some((message) => {
			if (message.type !== "verdict") return false;
			const payload = message.payload as Partial<VerdictPayload> | null;
			return payload?.resolvesMessageId === reviewId && payload.decision === decision;
		});
	const timingAnswer = messages.find((message) => {
		if (message.type !== "answer") return false;
		const payload = message.payload as Partial<AnswerPayload> | null;
		return payload?.resolvesMessageId === scenario.timingId;
	});

	if (task.state === "done") {
		process.stdout.write("Demo complete.\n");
	} else if (revised && verdict(revised.id, "approve")) {
		await host.action("edit_task", { id: task.id, state: "done" }, scenario.writerKey);
		process.stdout.write("Demo complete.\n");
	} else if (revised && verdict(revised.id, "reject")) {
		throw new Error("Revised reminder was rejected; start a fresh demo profile to replay.");
	} else if (revised) {
		process.stdout.write("Compare and approve the revised trial reminder, then advance.\n");
	} else if (first && verdict(first.id, "reject")) {
		await postReview(host, scenario, first.id);
		process.stdout.write("Revised reminder posted. Compare and approve it, then advance.\n");
	} else if (first && verdict(first.id, "approve")) {
		throw new Error("First reminder was approved instead of rejected; start a fresh demo profile.");
	} else if (first) {
		process.stdout.write("Reject the reminder for missing the billing day, then advance.\n");
	} else if (timingAnswer) {
		const payload = timingAnswer.payload as Partial<AnswerPayload> | null;
		if (payload?.option !== "Day 7") {
			throw new Error("Reminder timing was answered without Day 7; start a fresh demo profile.");
		}
		await postReview(host, scenario);
		process.stdout.write(
			"First reminder posted. Reject it for missing the billing day, then advance.\n",
		);
	} else {
		process.stdout.write("Answer Day 7 in Trial reminder, then advance.\n");
	}
}
