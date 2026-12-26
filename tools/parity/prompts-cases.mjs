// The cases tools/parity/prompts.mjs records. Every name is invented, from the demo company.
// A step is one inbox row; `asks` files a review or question for its session, `files` are
// notes its program leaves, `writes` are files changed before the step.

const product = { id: "t_product", name: "Product", defaultRunnerId: "u_finn" };
const finn = { id: "u_finn", name: "Finn Olsen", isAgent: false };
const maya = { id: "u_maya", name: "Мая Чен", isAgent: false };
const builder = { id: "a_builder", name: "Builder", isAgent: true };
const scout = { id: "a_scout", name: "Scout", isAgent: true };

const agent = (member, extra = {}) => ({
	id: member.id,
	kind: "ai",
	role: "Software engineer",
	status: "active",
	name: member.name,
	ownerUserId: finn.id,
	teams: [product],
	...extra,
});

const at = "2030-01-07T09:00:00.000Z";
const message = (id, sender, type, payload, extra = {}) => ({
	id,
	senderId: sender.id,
	type,
	payload,
	createdAt: at,
	deletedAt: null,
	redactedAt: null,
	...extra,
});
const said = (id, sender, text, extra = {}) => message(id, sender, "plain", { text, ...extra });
/** A thread as the server answers it: newest message first. */
const thread = (id, members, messages) => ({
	thread: { id, deletedAt: null },
	members,
	messages: [...messages].reverse(),
});

const onMessage = (threadId, msg) => ({
	id: `row_${msg.id}`,
	reason: "message",
	objectId: threadId,
	change: {
		actor: msg.senderId,
		objectId: threadId,
		after: { messageId: msg.id, type: msg.type, payload: msg.payload },
	},
});
const onReply = (threadId, asked, msg) => ({
	id: `row_${msg.id}`,
	reason: "review_answered",
	objectId: asked,
	change: {
		actor: msg.senderId,
		objectId: threadId,
		after: { messageId: msg.id, type: msg.type, payload: msg.payload },
	},
});
const onTask = (id, taskId) => ({ id, reason: "task_run", objectId: taskId, change: null });

const review = (id, sender, taskId) =>
	message(id, sender, "review", {
		title: "Ship the export",
		reasoning: ["Built it", "Want to publish"],
		...(taskId ? { taskId } : {}),
	});
const question = (id, sender) =>
	message(id, sender, "questionnaire", {
		title: "Which format?",
		question: "Pick one",
		options: ["CSV", "Excel"],
	});
const verdict = (id, target, decision, note) =>
	message(id, finn, "verdict", {
		resolvesMessageId: target,
		decision,
		...(note === undefined ? {} : { note }),
	});
const answer = (id, target, body) =>
	message(id, finn, "answer", { resolvesMessageId: target, ...body });

const doc = (id, title, extra = {}) => ({
	id,
	title,
	body: `# ${title}\n\nBody of ${id}.\n`,
	format: "markdown",
	version: 3,
	scopeKind: "team",
	slot: "ordinary",
	parentKind: null,
	parentId: null,
	parentChain: [],
	...extra,
});
const above = (id, title) => ({ id, title, scopeKind: "team", version: 2 });

const library = [
	doc("doc_rulemoney1", "Money is in cents", { slot: "rule" }),
	doc("doc_rulescript", "請求のきまり & «Rules»/2030", { slot: "rule", scopeKind: "factory" }),
	doc("doc_skillcheck", "review-checklist", { slot: "skill", body: "---\nname: review-checklist\n---\nCheck it.\n" }),
	doc("doc_skillemoji", "🚀 Launch: the *big* one", { slot: "skill" }),
	doc("doc_aboutself", "About Builder", { slot: "agent_file", parentKind: "agent", parentId: builder.id }),
	doc("doc_aboutfinn", "About Finn", { slot: "agent_file", parentKind: "agent", parentId: finn.id, scopeKind: "user" }),
	doc("doc_aboutnone", "Unbound about", { slot: "agent_file" }),
	doc("doc_promptrun", "Run prompt", { slot: "prompt" }),
	doc("doc_handbook", "Product handbook"),
	doc("doc_pricing", "Pricing 2030", {
		parentChain: [above("doc_handbook", "Product handbook"), above("doc_money", "Money & billing")],
	}),
	doc("doc_rollout", "Rollout plan.v2", { parentChain: [above("doc_handbook", "Product handbook")] }),
	doc("doc_dashboard", "Status board", { format: "html", body: "<title>Status</title>\n" }),
	doc("doc_abcdefgh1", "Twin"),
	doc("doc_abcdefgh2", "Twin"),
	doc("x", "Отчёт за неделю"),
];

const persona = `---
name: builder
---

# Builder

You build {{product}} in small steps.

Say what you did.
`;

const done = (id, what, state, extra = {}) => ({ id, what, by: "check", state, how: null, ...extra });

const exportTask = {
	task: {
		id: "T-1",
		title: "Export invoices — «CSV» 📄",
		description: "<p>Export <b>every</b> invoice.</p>\n<p>Include zero amounts.</p>",
		descriptionFormat: "html",
		state: "in_progress",
		ownerAgentId: builder.id,
		teamId: product.id,
		threadId: "th_task",
		paused: null,
		notes: "A note on the task record.",
		sourceDocumentId: "doc_pricing",
		dependencies: '["T-0"]',
		reviewMessageId: "m_old",
		doneWhen: [
			done("d1", "File downloads", "open", { how: "open it" }),
			done("d2", "Totals match", "met", { by: "review" }),
			done("d3", "Fast enough", "failed", { how: "" }),
		],
		reasons: [
			{ id: "r1", kind: "decision", what: "Use commas", state: "made", why: "Excel reads them" },
			{ id: "r2", kind: "assumption", what: "Under 10k rows", state: "open", why: null },
		],
	},
	attachments: ["doc_rollout"],
	ancestors: [
		{
			id: "T-root",
			title: "Billing",
			description: "Get paid on time.\nEvery month.",
			doneWhen: [done("g1", "Invoices go out", "open"), done("g2", "Old system off", "met"), done("g3", "No complaints", "failed")],
		},
		{ id: "T-parent", title: "Exports", description: null, doneWhen: [] },
	],
};

const taskThread = thread("th_task", [finn, maya, builder], [
	said("m_brief", finn, "Please take this."),
	review("m_review", builder, "T-1"),
	verdict("m_approve", "m_review", "approve", '  Ship it "now".\nThen tell me.  '),
	said("m_more", maya, "Добавьте итог, please — @a_builder"),
	question("m_question", builder),
	answer("m_answer", "m_question", { option: "CSV" }),
	question("m_question2", builder),
	answer("m_answer2", "m_question2", { text: 'Both, "if" cheap' }),
	review("m_review2", builder, "T-1"),
	verdict("m_reject", "m_review2", "reject", "Too slow"),
	said("m_after", finn, "One more thing after the task closed."),
]);
const inTask = (id) => taskThread.messages.find((m) => m.id === id);

const taskRun = {
	name: "task",
	agent: agent(builder),
	persona,
	documents: library,
	handover: "Last run left this.\n",
	tasks: { "T-1": exportTask },
	threads: { th_task: taskThread },
	threadTasks: { th_task: [{ id: "T-1", ownerAgentId: builder.id }] },
	steps: [
		{
			row: onTask("row_start", "T-1"),
			asks: "m_review",
			files: { "work/task-notes.md": "Halfway.\n", "work/artifacts/draft.csv": "a,b\n" },
		},
		{ row: onReply("th_task", "m_review", inTask("m_approve")) },
		{ row: onMessage("th_task", inTask("m_more")), asks: "m_question" },
		{
			row: onReply("th_task", "m_question", inTask("m_answer")),
			writes: { "work/session-notes.md": "Session notes.\n" },
			asks: "m_question2",
		},
		{ row: onReply("th_task", "m_question2", inTask("m_answer2")), asks: "m_review2" },
		{ row: onReply("th_task", "m_review2", inTask("m_reject")) },
		{
			row: onMessage("th_task", inTask("m_after")),
			tasks: { "T-1": { task: { ...exportTask.task, state: "done" } } },
		},
		{ row: onTask("row_again", "T-1"), handover: "Second notes, «again»." },
		// A run with no notes from before keeps what is in the folder.
		{ row: onTask("row_third", "T-1"), handover: null, writes: { "work/task-notes.md": "Kept.\n" } },
	],
};

const long = "word ".repeat(6000);
const chat = thread("th_chat", [finn, maya, scout, builder], [
	said("m_hello", finn, "Hello @a_scout, can you look?"),
	said("m_own", scout, "Looking now.\nSecond line."),
	said("m_other", builder, "I can help."),
	said("m_cyrillic", maya, "Привет — 你好 👋"),
	message("m_gone", finn, "plain", { text: "" }, { deletedAt: at }),
	message("m_redacted", finn, "plain", { redacted: true }, { redactedAt: at }),
	said("m_notice", scout, "Scout could not finish.", { notice: { kind: "failure" } }),
	said("m_app", finn, "<button>Run</button>", { format: "html" }),
	said("m_blank", finn, "   \n "),
	said("m_stranger", { id: "u_gone" }, "I left the team."),
	said("m_labelled", finn, "Finn Olsen (@u_finn): quoted line"),
	said("m_long", finn, long),
	review("m_review", scout),
	verdict("m_reject", "m_review", "reject", "Not yet"),
	question("m_question", scout),
	answer("m_answer", "m_question", { text: long }),
	said("m_again", maya, "And once more, please."),
	question("m_question2", scout),
	answer("m_answer2", "m_question2", { option: "Excel" }),
	review("m_review2", scout),
	verdict("m_approve", "m_review2", "approve"),
	said("m_html", finn, "<p>From an app</p>", { format: "html" }),
]);
const inChat = (id) => chat.messages.find((m) => m.id === id);

const conversation = {
	name: "conversation",
	program: "codex",
	agent: agent(scout, { teams: [] }),
	threads: { th_chat: chat },
	steps: [
		{ row: onMessage("th_chat", inChat("m_hello")), asks: "m_review" },
		{ row: onReply("th_chat", "m_review", inChat("m_reject")) },
		{ row: onMessage("th_chat", inChat("m_again")), asks: "m_question" },
		{ row: onReply("th_chat", "m_question", inChat("m_answer")) },
		{ row: onMessage("th_chat", inChat("m_html")), asks: "m_question2", noProgramSession: true },
		{ row: onReply("th_chat", "m_question2", inChat("m_answer2")), asks: "m_review2", noProgramSession: true },
		{ row: onReply("th_chat", "m_review2", inChat("m_approve")) },
	],
};

const runChat = thread("th_run", [finn, { id: "a_run", name: "Claude for Finn Olsen", isAgent: true }], [
	said("m_ask", finn, "What is our price?"),
	said("m_follow", finn, "And in euros?"),
	question("m_question", { id: "a_run" }),
	answer("m_answer", "m_question", { option: "CSV" }),
]);
const inRun = (id) => runChat.messages.find((m) => m.id === id);
const programRun = {
	name: "program-run",
	agent: agent(
		{ id: "a_run", name: "Claude for Finn Olsen" },
		{ run: true, program: "claude-code" },
	),
	documents: library,
	threads: { th_run: runChat },
	steps: [
		{ row: onMessage("th_run", inRun("m_ask")) },
		{ row: onMessage("th_run", inRun("m_follow")), asks: "m_question", noProgramSession: true },
		{ row: onReply("th_run", "m_question", inRun("m_answer")) },
	],
};

const bare = (id, extra) => ({
	task: {
		id,
		title: "Tidy up",
		description: null,
		state: "ready",
		ownerAgentId: null,
		teamId: product.id,
		paused: null,
		doneWhen: [],
		reasons: [],
		...extra,
	},
	ancestors: [],
	attachments: [],
});

const emptyTask = {
	name: "empty-task",
	agent: agent(builder),
	tasks: { "T-9": bare("T-9") },
	steps: [{ row: onTask("row_empty", "T-9") }],
};

const outsideTeam = {
	name: "outside-team",
	agent: agent(scout, { teams: [] }),
	persona: "Be brief.",
	tasks: { "T-8": bare("T-8", { threadId: "th_task" }) },
	threads: { th_task: taskThread },
	steps: [{ row: onTask("row_outside", "T-8") }],
};

const huge = {
	name: "long",
	agent: agent(builder),
	persona: `# Long\n\n${"Keep every word. ".repeat(2000)}`,
	documents: [doc("doc_longtitle", "T".repeat(200), { body: long })],
	handover: long,
	tasks: {
		"T-7": bare("T-7", {
			title: "Long ".repeat(200),
			description: long,
			threadId: "th_long",
			ownerAgentId: builder.id,
			state: "in_progress",
			doneWhen: Array.from({ length: 40 }, (_, i) => done(`d${i}`, `${"line ".repeat(100)}${i}`, "open")),
		}),
	},
	threads: {
		th_long: thread("th_long", [finn, builder], [
			said("m_long", finn, long),
			review("m_review", builder, "T-7"),
			verdict("m_approve", "m_review", "approve", long),
		]),
	},
	steps: [],
};
const inLong = (id) => huge.threads.th_long.messages.find((m) => m.id === id);
huge.steps = [
	{ row: onTask("row_long", "T-7"), asks: "m_review" },
	{ row: onReply("th_long", "m_review", inLong("m_approve")) },
	{ row: onMessage("th_long", inLong("m_long")) },
];

// Verdict variants without notes, empty answer, approve closing a met task without resume,
// edited/redacted messages before pickup.
const replyThread = thread("th_replies", [finn, builder], [
	said("m_init", finn, "Start."),
	review("m_rev_a", builder, "T-2"),
	verdict("m_app_plain", "m_rev_a", "approve"),
	review("m_rev_d", builder, "T-2"),
	verdict("m_dec_plain", "m_rev_d", "reject"),
	question("m_q_empty", builder),
	answer("m_ans_empty", "m_q_empty", {}),
	// Edited in thread after the inbox row arrived with the original words.
	said("m_edited", finn, "Edited words after arrival"),
	// Redacted in thread after the inbox row arrived with the original words.
	message("m_redacted_late", finn, "plain", { redacted: true }, { redactedAt: at }),
	review("m_rev_cold", builder, "T-2"),
	verdict("m_app_cold", "m_rev_cold", "approve"),
	review("m_rev_dec_cold", builder, "T-2"),
	verdict("m_dec_cold", "m_rev_dec_cold", "reject"),
]);
const inReply = (id) => replyThread.messages.find((m) => m.id === id);
const replies = {
	name: "replies",
	agent: agent(builder),
	tasks: {
		"T-2": bare("T-2", {
			title: "Close on approve",
			state: "in_progress",
			ownerAgentId: builder.id,
			threadId: "th_replies",
			doneWhen: [done("d1", "All checked", "met")],
		}),
	},
	threads: { th_replies: replyThread },
	steps: [
		{ row: onMessage("th_replies", inReply("m_init")), asks: "m_rev_a" },
		{ row: onReply("th_replies", "m_rev_a", inReply("m_app_plain")), asks: "m_rev_d" },
		{ row: onReply("th_replies", "m_rev_d", inReply("m_dec_plain")), asks: "m_q_empty" },
		{ row: onReply("th_replies", "m_q_empty", inReply("m_ans_empty")) },
		{ row: onMessage("th_replies", said("m_edited", finn, "Original words at arrival")) },
		{
			row: onMessage("th_replies", said("m_redacted_late", finn, "Words before redaction")),
			asks: "m_rev_cold",
			noProgramSession: true,
		},
		{ row: onReply("th_replies", "m_rev_cold", inReply("m_app_cold")), asks: "m_rev_dec_cold", noProgramSession: true },
		{ row: onReply("th_replies", "m_rev_dec_cold", inReply("m_dec_cold")) },
	],
};

// Retries reuse the same folder: with handover notes `work/` is wiped and re-seeded;
// without handover notes `work/task-notes.md` survives while the rest of `work/` is cleaned.
const retry = {
	name: "retry",
	agent: agent(builder),
	tasks: {
		"T-3": bare("T-3", { title: "Retryable work", state: "in_progress", ownerAgentId: builder.id }),
	},
	steps: [
		{
			row: onTask("row_retry_with_notes", "T-3"),
			handover: "Seeded notes.\n",
			files: {
				"work/task-notes.md": "Attempt 1 wrote this.\n",
				"work/session-notes.md": "Attempt 1 session.\n",
				"work/artifacts/out.txt": "wip\n",
			},
		},
		{ retry: true },
		{
			row: onTask("row_retry_no_notes", "T-3"),
			handover: null,
			files: {
				"work/task-notes.md": "Kept across retry.\n",
				"work/session-notes.md": "Wiped on retry.\n",
				"work/artifacts/out.txt": "wip2\n",
			},
		},
		{ retry: true },
	],
};

// Handover to another agent + helper message in another agent's task thread (shareRepoOf).
const handoverThread = thread("th_handover", [finn, builder, scout], [
	said("m_help", finn, "Can @a_scout check this?"),
]);
const handover = {
	name: "handover",
	agent: agent(scout),
	persona: "You are Scout.",
	handover: "Builder finished the first half.\n",
	tasks: {
		"T-4": bare("T-4", {
			title: "Picked up after handover",
			description: "Finish the second half.",
			state: "in_progress",
			ownerAgentId: scout.id,
			threadId: "th_handover",
		}),
	},
	threads: { th_handover: handoverThread },
	threadTasks: { th_handover: [{ id: "T-4", ownerAgentId: builder.id }] },
	steps: [
		{ row: onMessage("th_handover", handoverThread.messages[0]) },
		{ row: onTask("row_handover", "T-4") },
	],
};

// Odd text: NEL, BOM, CRLF, lone trailing newline, quotes/backslashes and emoji in titles.
const oddDocs = [
	doc("doc_oddquote1", 'Quote "and" \\ slash.txt', { body: "line1\r\nline2\n" }),
	doc("doc_oddquote2", 'Back\\slash "quote"', { body: "\u{feff}bom\u{85}nel\n" }),
	doc("doc_oddemoji1", "🚀 Rocket.md", { body: "emoji with ext\n" }),
	doc("doc_oddemoji2", "✨ Stars", { body: "emoji no ext\n" }),
];
const oddThread = thread("th_odd", [finn, builder], [
	said("m_odd_nel", finn, "\u{85}"),
	said("m_odd_bom", finn, "\u{feff}   \n"),
	said("m_odd_crlf", finn, "first\r\nsecond\n"),
	review("m_odd_rev", builder, "T-5"),
	verdict("m_odd_v1", "m_odd_rev", "approve", "\u{feff} \u{85}note\r\nline2 \u{feff}"),
	review("m_odd_rev2", builder, "T-5"),
	verdict("m_odd_v2", "m_odd_rev2", "reject", "\u{feff}\r\n "),
]);
const inOdd = (id) => oddThread.messages.find((m) => m.id === id);
const oddText = {
	name: "odd-text",
	agent: agent(builder),
	documents: oddDocs,
	tasks: {
		"T-5": bare("T-5", {
			title: 'Odd "title" \\ 🚀\n',
			description: "line1\r\nline2\n",
			state: "in_progress",
			ownerAgentId: builder.id,
			threadId: "th_odd",
		}),
	},
	threads: { th_odd: oddThread },
	steps: [
		{ row: onTask("row_odd_task", "T-5"), asks: "m_odd_rev" },
		{ row: onReply("th_odd", "m_odd_rev", inOdd("m_odd_v1")), asks: "m_odd_rev2" },
		{ row: onReply("th_odd", "m_odd_rev2", inOdd("m_odd_v2")), noProgramSession: true },
		{ row: onMessage("th_odd", inOdd("m_odd_crlf")) },
	],
};

export const cases = [
	taskRun,
	conversation,
	programRun,
	emptyTask,
	outsideTeam,
	huge,
	replies,
	retry,
	handover,
	oddText,
];
