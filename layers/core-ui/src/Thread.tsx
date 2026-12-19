import {
	type DocumentRow,
	type HuddlePayload,
	isRedactedPayload,
	type Message,
	type PlainReadPayload,
	type QuestionnairePayload,
	type ReviewPayload,
	type ServerSession,
	SYSTEM_ACTOR_ID,
	SYSTEM_ACTOR_NAME,
	type Task,
	type VerdictPayload,
} from "@hyperidle/domain-model";
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { AppCard, MadeCard } from "./Apps";
import { call, type InputOf } from "./api";
import { APP_SANDBOX, isInlinePage } from "./app-frame";
import { Composer } from "./Composer";
import { Failed } from "./Failed";
import {
	getActiveHuddleId,
	isMicOpen,
	isMuted,
	muteHuddleCall,
	onCallChange,
	onHuddleProblem,
	startHuddleCall,
	stopHuddleCall,
	updateHuddlePeople,
} from "./huddle-call";
import { listen } from "./live";
import { Avatar, Event, Msg } from "./Msg";
import { useSealedPage } from "./ReviewPart";
import { RichText } from "./RichText";
import { senderLooks } from "./senders";
import { initials, shortName, teamsOf } from "./sidebar-lists";
import { clock, huddleLabel, runBanner, timeline, titleFrom, workState } from "./thread-timeline";
import { useAction } from "./useAction";

/**
 * HAND OFF — one thread on real data. Its messages come in live; the work item it handed off
 * carries its state in place; while an agent works on it, one line says so and can show its
 * steps, but the session never enters the thread.
 */
interface Person {
	readonly name: string;
	readonly human: boolean;
	readonly run?: boolean;
	readonly hasKey?: boolean;
	readonly runnerConnected?: boolean;
	readonly status?: string;
	readonly program?: string | null;
	readonly discipline?: string | null;
}
export type People = ReadonlyMap<string, Person>;

const NO_MESSAGES: readonly Message[] = [];
const NO_DOCS: readonly DocumentRow[] = [];

/** Re-render every half minute, so "12m" keeps up. */
export function useNow(): number {
	const [now, setNow] = useState(Date.now());
	useEffect(() => {
		const timer = setInterval(() => setNow(Date.now()), 30_000);
		return () => clearInterval(timer);
	}, []);
	return now;
}

/** The agent's work, as a reference: it carries its state in place and opens the task. */
function WorkItem({
	task,
	owner,
	openReviews,
}: {
	task: Task;
	owner: string;
	openReviews: number;
}) {
	const navigate = useNavigate();
	const state = workState(task, openReviews);
	return (
		<button type="button" className="workitem" onClick={() => navigate(`/work/${task.id}`)}>
			<div>
				<div className="workitem-title">{task.title}</div>
				<div className="workitem-sub">{owner} owns this</div>
			</div>
			<span className="workitem-state">
				<span className={state.dot ? `dot dot--${state.dot}` : "dot"} />
				{state.words}
				<span className="workitem-go">Open ›</span>
			</span>
		</button>
	);
}

/** An ask with real options. Picking one answers it; then the card shows the choice in place. */
function Question({
	message,
	answer,
	askerIsAgent,
	yours,
	answeredBy,
	onPick,
}: {
	message: Message;
	answer: string | null;
	askerIsAgent: boolean;
	yours: boolean;
	answeredBy: string;
	onPick: (option: string) => void;
}) {
	const q = message.payload as QuestionnairePayload;
	const open = message.resolvedAt === null;
	const waiting = askerIsAgent ? "Stuck" : "Needs input";
	return (
		<div className="card">
			<div className="card-head">
				<span className={open && !yours ? "chip chip--flag" : "chip chip--quiet"}>
					{open ? waiting : "Answered"}
				</span>
			</div>
			<p className="card-q">{q.title}</p>
			{q.question && (
				<div className="card-why">
					<RichText text={q.question} />
				</div>
			)}
			{q.options.length > 0 && (
				<div className="card-opts">
					{q.options.map((option) => (
						<button
							key={option}
							type="button"
							className="opt"
							aria-pressed={answer === option}
							disabled={!open || yours}
							onClick={() => onPick(option)}
						>
							<b>{option}</b>
							{answer === option && <span>chosen by {answeredBy}</span>}
						</button>
					))}
				</div>
			)}
		</div>
	);
}

/** A review card: title, first reasoning line, file count, preview thumbnail, "Look at it". */
/** The small look at a review's page. It runs in the same seal as the live preview, so it can neither open windows nor reach the app. */
function Thumb({ url }: { url: string }) {
	const inline = isInlinePage(url);
	const page = useSealedPage(url, inline);
	// @lore: a sealed frame whose srcdoc arrives after an empty first load stays blank in the packaged app (measured) — mount it with its page
	if (inline && page === null) return null;
	return (
		<iframe
			title="Review preview"
			tabIndex={-1}
			className="review-thumb-frame"
			sandbox={APP_SANDBOX}
			{...(inline ? { srcDoc: page ?? "" } : { src: url })}
		/>
	);
}

function Review({
	message,
	verdict,
	you,
	people,
	threadId,
}: {
	message: Message;
	verdict: VerdictPayload | null;
	you: string;
	people: People;
	threadId: string;
}) {
	const navigate = useNavigate();
	const r = message.payload as ReviewPayload;
	const open = message.resolvedAt === null;
	const reviewer = r.reviewer ? people.get(r.reviewer) : undefined;
	const yours = open && message.senderId !== you && (!r.reviewer || r.reviewer === you);
	const look = () => navigate(`/conversations/${threadId}?review=${message.id}`);
	const parts = r.parts ?? [];
	const codeFileCount = parts.reduce((n, p) => (p.kind === "code" ? n + p.files.length : n), 0);
	const previewPart = parts.find((p) => p.kind === "preview");
	const previewUrl = previewPart && previewPart.kind === "preview" ? previewPart.url : null;
	return (
		<div className={yours ? "review" : "review review--theirs"}>
			<div className="review-head">
				<span className="chip chip--quiet">Review</span>
				<span className="review-what">{r.title}</span>
				<span className="review-owner">
					{!open ? (
						<span className="chip chip--quiet">
							{verdict?.decision === "reject" ? "Rejected" : "Approved"}
						</span>
					) : yours ? (
						<span className="chip chip--flag">Needs review</span>
					) : reviewer ? (
						<>
							<Avatar who={initials(reviewer.name)} human={reviewer.human} />
							{reviewer.name} · told {clock(message.createdAt)}
						</>
					) : (
						<span className="chip chip--quiet">Needs review</span>
					)}
				</span>
			</div>
			{r.reasoning[0] && <p className="review-first">{r.reasoning[0]}</p>}
			{codeFileCount > 0 && (
				<div className="review-meta">
					<span className="review-files">
						{codeFileCount} {codeFileCount === 1 ? "file" : "files"} changed
					</span>
				</div>
			)}
			{previewUrl && (
				<div className="review-thumb" aria-hidden="true">
					<Thumb url={previewUrl} />
				</div>
			)}
			<div className="review-foot">
				{open ? (
					<>
						<button type="button" className={yours ? "btn btn--accent" : "btn"} onClick={look}>
							Look at it
						</button>
						{!yours && (
							<span className="review-note">
								{reviewer ? `Needs review by ${reviewer.name.split(" ")[0]}` : "Needs review"}
							</span>
						)}
					</>
				) : (
					<>
						<button type="button" className="btn" onClick={look}>
							Look at it
						</button>
						{verdict?.note && <span className="review-note">{verdict.note}</span>}
					</>
				)}
			</div>
		</div>
	);
}

/** One message's body inside its sender's block. */
export function Body({
	message,
	threadId,
	you,
	people,
	resolving,
	onAnswer,
}: {
	message: Message;
	threadId: string;
	you: string;
	people: People;
	resolving: ReadonlyMap<string, Message>;
	onAnswer: (question: Message, option: string) => void;
}) {
	if (message.redactedAt || isRedactedPayload(message.payload))
		return <p className="msg-para msg-gone">This message was removed.</p>;
	if (message.type === "huddle") return null;
	const by = resolving.get(message.id);
	if (message.type === "questionnaire") {
		const answer = by?.type === "answer" ? (by.payload as { option?: string }).option : undefined;
		return (
			<Question
				message={message}
				answer={answer ?? null}
				askerIsAgent={!people.get(message.senderId)?.human}
				yours={message.senderId === you}
				answeredBy={by ? (by.senderId === you ? "you" : (people.get(by.senderId)?.name ?? "")) : ""}
				onPick={(option) => onAnswer(message, option)}
			/>
		);
	}
	if (message.type === "review")
		return (
			<div className="reviews">
				<Review
					message={message}
					verdict={by?.type === "verdict" ? (by.payload as VerdictPayload) : null}
					you={you}
					people={people}
					threadId={threadId}
				/>
			</div>
		);
	const p = message.payload as PlainReadPayload;
	if (p.format === "html")
		return <AppCard page={p.text} of={{ kind: "message", threadId, id: message.id }} inline />;
	const mentions = (p.refs ?? []).flatMap((r) => (r.kind === "mention" ? [r.sourceText] : []));
	return <RichText text={p.text} mentions={mentions} />;
}

/**
 * Returns display name and why for the first mentioned agent if the newest message is a plain
 * message from a human with an @agent ref. Used to show a "waiting" banner when no session is
 * active.
 *
 * Expects messages in ascending order (oldest first) — the same order Thread.tsx renders them
 * after reversing open_thread's newest-first response. The newest message is the last element.
 *
 * @lore: @claude refs carry the run-row UUID, not "program:claude" — thread-actions.ts replaces identityId on send; check runnerConnected on the People entry.
 */
export function pendingAgentMention(
	messages: readonly Message[],
	people: People,
): { displayName: string; why: string } | null {
	const newest = messages[messages.length - 1];
	if (!newest) return null;
	if (newest.type !== "plain") return null;
	if (newest.senderId === SYSTEM_ACTOR_ID) return null;
	const sender = people.get(newest.senderId);
	if (!sender?.human) return null; // only show when a human sent the last message
	const p = newest.payload as {
		refs?: Array<{ kind: string; identityId: string; displayName: string }>;
	};
	const refs = p.refs ?? [];
	for (const r of refs) {
		if (r.kind !== "mention") continue;
		const mentioned = people.get(r.identityId);
		if (!mentioned || mentioned.human) continue;
		// For run-rows: show why based on live runner connection (from WsConnectionHub via search_users).
		if (mentioned.run) {
			const why =
				mentioned.runnerConnected === false
					? "No runner is connected. Open the HyperIdle app to let it reply."
					: "";
			return { displayName: r.displayName, why };
		}
		// Named agent (not a run-row): just show waiting with no explanation.
		return { displayName: r.displayName, why: "" };
	}
	return null;
}

export function threadWaitingText(
	messages: readonly Message[],
	people: People,
	queuedAgentName?: string,
): string | null {
	const pending = pendingAgentMention(messages, people);
	if (pending?.why) return `Waiting for ${pending.displayName} to respond — ${pending.why}`;
	if (queuedAgentName) return `${queuedAgentName} is waiting to work on this`;
	return pending ? `Waiting for ${pending.displayName} to respond` : null;
}

/** Each answered question or decided review, by the message that answered or decided it. */
export function resolvingOf(messages: readonly Message[]): ReadonlyMap<string, Message> {
	return new Map(
		messages.flatMap((m): [string, Message][] =>
			(m.type === "answer" || m.type === "verdict") && !isRedactedPayload(m.payload)
				? [[(m.payload as { resolvesMessageId: string }).resolvesMessageId, m]]
				: [],
		),
	);
}

/** Everyone who can be in a thread, by id. */
export function peopleOf(
	users: readonly {
		readonly id: string;
		readonly name: string;
		readonly kind: string;
		readonly run?: boolean;
		readonly hasKey?: boolean;
		readonly runnerConnected?: boolean;
		readonly status?: string;
		readonly program?: string | null;
		readonly discipline?: string | null;
	}[],
): People {
	return new Map([
		[SYSTEM_ACTOR_ID, { name: SYSTEM_ACTOR_NAME, human: false }],
		...users.map((u): [string, Person] => [
			u.id,
			{
				name: u.name,
				human: u.kind === "human",
				run: u.run,
				hasKey: u.hasKey,
				runnerConnected: u.runnerConnected,
				status: u.status,
				program: u.program,
				discipline: u.discipline,
			},
		]),
	]);
}

export function ThreadPage({ id, firstStart }: { id: string; firstStart: boolean }) {
	const navigate = useNavigate();
	const me = useAction("open_user", {});
	const users = useAction("search_users", { runs: true }, ["users", "tasks", `thread:${id}`]);
	const view = useAction("open_thread", { id }, [`thread:${id}`, "tasks", "users"]);
	const inThread = useAction("search_tasks", { threadId: id }, ["tasks"]);
	const tasks = (inThread.data ?? []).filter(
		(t, _, all) => !all.some((p) => p.id === t.parentTaskId),
	);
	const taskTopics = tasks.map((t) => `task:${t.id}`).join(" ");
	const reloadTasks = inThread.reload;
	useEffect(
		() => (taskTopics ? listen(taskTopics.split(" "), reloadTasks) : undefined),
		[taskTopics, reloadTasks],
	);
	const madeHere = useAction("search_documents", { parent: { kind: "thread", id } }, [
		`thread:${id}`,
		"documents",
	]);
	const activeSessions = useAction("search_sessions", { threadId: id }, [`thread:${id}`]);
	const [problem, setProblem] = useState<string | null>(null);
	const scroll = useRef<HTMLDivElement>(null);

	const you = me.data?.user?.id ?? "";
	const people = peopleOf(users.data ?? []);
	const firstName = (uid: string) => {
		const person = people.get(uid);
		return uid === you ? "You" : person ? shortName(person) : "Someone";
	};

	const sessions = activeSessions.data ?? [];
	const runningSession = sessions.find((s): s is ServerSession => s.state === "running");
	const queuedSession = sessions.find((s): s is ServerSession => s.state === "queued");

	const stopRunningSession = async (): Promise<void> => {
		if (!runningSession) return;
		const res = await call("stop_session", { id: runningSession.id });
		if (!res.ok) {
			setProblem(res.problems[0]?.message ?? "Could not stop the session.");
			return;
		}
		activeSessions.reload();
	};

	const messages = [...(view.data?.messages ?? NO_MESSAGES)]
		.filter((m) => m.deletedAt === null)
		.reverse();
	const waitingText = runningSession
		? null
		: threadWaitingText(messages, people, queuedSession && firstName(queuedSession.agentId));
	const resolving = resolvingOf(messages);
	const lookOf = senderLooks(
		messages.map((m) => m.senderId),
		people,
		you,
	);
	const openSender = (senderId: string) =>
		senderId !== SYSTEM_ACTOR_ID && people.get(senderId)?.human === false
			? () => void navigate(`/people/${encodeURIComponent(senderId)}`)
			: undefined;
	const entries = timeline(messages, tasks, firstName, madeHere.data ?? NO_DOCS);
	const [openHuddleKeys, setOpenHuddleKeys] = useState<ReadonlySet<string>>(new Set());
	const [callProblem, setCallProblem] = useState<string | null>(null);

	useEffect(() => {
		onHuddleProblem(setCallProblem);
		return () => {
			onHuddleProblem(null);
		};
	}, []);
	// The live huddle in this thread, if any.
	const liveHuddleEntry = entries.find(
		(e): e is Extract<(typeof entries)[number], { kind: "huddle" }> =>
			e.kind === "huddle" && (e.huddleMessage.payload as HuddlePayload).endedAt === null,
	);
	const liveHuddle = liveHuddleEntry?.huddleMessage;
	const liveHuddlePayload = liveHuddle ? (liveHuddle.payload as HuddlePayload) : null;
	// Ref to read the latest payload in effects without re-triggering on every payload change.
	const latestHuddlePayload = useRef(liveHuddlePayload);
	latestHuddlePayload.current = liveHuddlePayload;
	const inHuddle =
		liveHuddlePayload?.people.some((p) => p.id === you && p.leftAt === null) ?? false;
	/** True when the call module is running for this thread's live huddle. */
	const activeHuddleId = useSyncExternalStore(onCallChange, getActiveHuddleId);
	const inCall = activeHuddleId === liveHuddle?.id;
	const micOpen = useSyncExternalStore(onCallChange, isMicOpen);
	const muted = useSyncExternalStore(onCallChange, isMuted);
	const otherHumans = (view.data?.members ?? []).filter((m) => !m.isAgent && m.id !== you);
	const canStartHuddle = !!window.__HYPERIDLE__ && otherHumans.length > 0 && !liveHuddle;

	// Auto-open the live huddle entry when you are in it.
	useEffect(() => {
		if (liveHuddleEntry?.key && inHuddle) {
			setOpenHuddleKeys((s) => new Set([...s, liveHuddleEntry.key]));
		}
	}, [liveHuddleEntry?.key, inHuddle]);

	// Keep connections in sync with the current huddle people list.
	const huddlePeopleKey = liveHuddlePayload ? JSON.stringify(liveHuddlePayload.people) : "";
	useEffect(() => {
		if (!(huddlePeopleKey && getActiveHuddleId())) return;
		updateHuddlePeople(latestHuddlePayload.current?.people ?? []);
	}, [huddlePeopleKey]);

	const startHuddle = async (): Promise<void> => {
		setCallProblem(null);
		const res = await call("send_message", { threadId: id, huddle: {} });
		if (!res.ok) {
			setProblem(res.problems[0]?.message ?? "Could not start huddle.");
			return;
		}
		view.reload();
		const huddleId = (res.data.message as Message).id;
		const failed = await startHuddleCall(huddleId, you, id, []);
		if (failed) {
			setProblem(failed);
			view.reload();
		}
	};

	const joinHuddle = async (): Promise<void> => {
		if (!liveHuddle) return;
		setCallProblem(null);
		const res = await call("adjust_thread", { id, message: { id: liveHuddle.id, huddle: "join" } });
		if (!res.ok) {
			setProblem(res.problems[0]?.message ?? "Could not join huddle.");
			return;
		}
		view.reload();
		// Who is in as of your join, not as this page last saw it: someone may have joined since.
		const joined = res.data.messages.find((m) => m.id === liveHuddle.id)?.payload as
			| HuddlePayload
			| undefined;
		const alreadyJoined = joined?.people.filter((p) => p.leftAt === null).map((p) => p.id) ?? [];
		const failed = await startHuddleCall(liveHuddle.id, you, id, alreadyJoined);
		if (failed) {
			setProblem(failed);
			view.reload();
		}
	};

	const leaveHuddle = async (): Promise<void> => {
		if (!liveHuddle) return;
		stopHuddleCall();
		await call("adjust_thread", { id, message: { id: liveHuddle.id, huddle: "leave" } });
		view.reload();
	};

	const toggleMute = (): void => muteHuddleCall(!muted);

	// A thread opens at its newest message, and follows new ones in.
	const filled = entries.length + people.size;
	// biome-ignore lint/correctness/useExhaustiveDependencies: `filled` changes whenever more of the thread arrives
	useLayoutEffect(() => {
		const el = scroll.current;
		if (el) el.scrollTop = el.scrollHeight;
	}, [filled]);

	const send = async (body: InputOf<"send_message">): Promise<boolean> => {
		const sent = await call("send_message", body);
		setProblem(sent.ok ? null : (sent.problems[0]?.message ?? "It did not send."));
		if (sent.ok) {
			view.reload();
		}
		return sent.ok;
	};

	if (view.problems)
		return (
			<section className="thread">
				<header className="thread-head">
					<span className="chip chip--quiet">Thread</span>
				</header>
				<div className="thread-scroll">
					<Failed what="This thread" why={view.problems[0]?.message} onRetry={view.reload} />
				</div>
			</section>
		);

	const archived =
		view.data?.thread.resolvedAt !== null && view.data?.thread.resolvedAt !== undefined;
	const pinned = view.data?.thread.pinned ?? false;
	const toggleArchive = async (): Promise<void> => {
		const res = await call("adjust_thread", { id, resolved: !archived });
		if (res.ok) view.reload();
		else setProblem(res.problems[0]?.message ?? "Could not update the thread.");
	};
	const togglePin = async (): Promise<void> => {
		const res = await call("adjust_thread", { id, pinned: !pinned });
		if (res.ok) view.reload();
		else setProblem(res.problems[0]?.message ?? "Could not update the thread.");
	};

	return (
		<section className="thread">
			<header className="thread-head">
				<span className="chip chip--quiet">Thread</span>
				<h2 title={view.data?.thread.computedTitle}>{view.data?.thread.computedTitle ?? ""}</h2>
				{view.data && (
					<span className="thread-head-acts">
						<button
							type="button"
							className="btn"
							aria-pressed={pinned}
							onClick={() => void togglePin()}
						>
							{pinned ? "Pinned" : "Pin"}
						</button>
						{(archived || view.data.headMessageId === null) && (
							<button
								type="button"
								className="btn"
								aria-pressed={archived}
								onClick={() => void toggleArchive()}
							>
								{archived ? "Unarchive" : "Archive"}
							</button>
						)}
						{canStartHuddle && (
							<button type="button" className="btn btn--huddle" onClick={() => void startHuddle()}>
								Huddle
							</button>
						)}
					</span>
				)}
			</header>

			{inCall && (
				<div className="huddle-strip">
					<span className="huddle-strip-label">
						{micOpen ? "In huddle" : "Waiting for the microphone. If macOS asks, allow it."}
					</span>
					<button type="button" className={muted ? "btn btn--accent" : "btn"} onClick={toggleMute}>
						{muted ? "Unmute" : "Mute"}
					</button>
					<button type="button" className="btn btn--leave" onClick={() => void leaveHuddle()}>
						Leave
					</button>
				</div>
			)}
			{!inCall && liveHuddle && (
				<div className="huddle-banner">
					<span>
						{firstName(liveHuddle.senderId)} started a huddle
						{window.__HYPERIDLE__ ? "" : " · join it from the desktop app"}
					</span>
					{window.__HYPERIDLE__ && (
						<button type="button" className="btn" onClick={() => void joinHuddle()}>
							Join
						</button>
					)}
				</div>
			)}
			{callProblem && <p className="composer-problem">{callProblem}</p>}

			{runningSession && (
				<div className="session-banner">
					<span>
						{runBanner(runningSession.agentId, messages, firstName, you, runningSession.startedAt)}
					</span>
					<button type="button" className="btn" onClick={() => void stopRunningSession()}>
						Stop
					</button>
				</div>
			)}
			{waitingText && (
				<div className="session-banner session-banner--waiting">
					<span>{waitingText}</span>
				</div>
			)}

			<div className="thread-scroll" ref={scroll} role="log" aria-label="Messages">
				{entries.map((e) => {
					if (e.kind === "event") return <Event key={e.key}>{e.text}</Event>;
					if (e.kind === "made") return <MadeCard key={e.key} doc={e.doc} />;
					if (e.kind === "huddle") {
						const hp = e.huddleMessage.payload as HuddlePayload;
						const isOpen = openHuddleKeys.has(e.key);
						return (
							<div key={e.key}>
								<button
									type="button"
									className="huddle-fold-btn"
									onClick={() =>
										setOpenHuddleKeys((s) => {
											const n = new Set(s);
											if (n.has(e.key)) n.delete(e.key);
											else n.add(e.key);
											return n;
										})
									}
								>
									{huddleLabel(hp, firstName)}
								</button>
								{isOpen &&
									e.messages.map((m) => {
										return (
											<Msg
												key={m.id}
												{...lookOf(m.senderId)}
												at={clock(m.createdAt)}
												onWhoClick={openSender(m.senderId)}
											>
												<Body
													message={m}
													threadId={id}
													you={you}
													people={people}
													resolving={resolving}
													onAnswer={(question, option) =>
														void send({
															threadId: id,
															answer: { resolvesMessageId: question.id, option },
														})
													}
												/>
											</Msg>
										);
									})}
							</div>
						);
					}
					if (e.kind === "task")
						return (
							<WorkItem
								key={e.key}
								task={e.task}
								owner={(() => {
									if (e.task.ownerAgentId) return firstName(e.task.ownerAgentId);
									const s = sessions.find((sess) => sess.taskId === e.task.id);
									return s ? firstName(s.agentId) : "Nobody";
								})()}
								openReviews={
									messages.filter(
										(m) =>
											m.type === "review" &&
											m.resolvedAt === null &&
											(m.payload as ReviewPayload).taskId === e.task.id,
									).length
								}
							/>
						);
					const spot = (e.messages[0]?.payload as PlainReadPayload | undefined)?.anchor?.label;
					const msg = (
						<Msg
							key={e.key}
							{...lookOf(e.senderId)}
							at={spot ? `${clock(e.at)} · on ${spot}` : clock(e.at)}
							onWhoClick={openSender(e.senderId)}
						>
							{e.messages.map((m) => (
								<Body
									key={m.id}
									message={m}
									threadId={id}
									you={you}
									people={people}
									resolving={resolving}
									onAnswer={(question, option) =>
										void send({
											threadId: id,
											answer: { resolvesMessageId: question.id, option },
										})
									}
								/>
							))}
						</Msg>
					);
					return msg;
				})}
			</div>

			{problem && <p className="composer-problem">{problem}</p>}
			{(!firstStart || view.data) && (
				<Composer
					label="Reply"
					placeholder="Reply, or @someone…"
					pickerHead="Hand to"
					pickerKeys={["hand off", "keep it"]}
					initialText={firstStart && messages.length === 0 ? "@claude " : ""}
					onSend={(text) => send({ threadId: id, text })}
				/>
			)}
		</section>
	);
}

/** A conversation you start yourself: empty until you say what it is about and who is in it. */
export function NewConversation() {
	const navigate = useNavigate();
	const [search] = useSearchParams();
	const users = useAction("search_users", {}, ["users"]);
	const [problem, setProblem] = useState<string | null>(null);
	const teamId = search.get("team");
	const team = teamId ? teamsOf(users.data ?? []).find((t) => t.id === teamId) : undefined;
	return (
		<section className="thread">
			<header className="thread-head">
				<span className="chip chip--quiet">Thread</span>
				<h2>New conversation</h2>
				<span className="meta">{team ? `in ${team.name} · not sent yet` : "not sent yet"}</span>
			</header>
			<div className="thread-scroll">
				<p className="opened-note">
					{team
						? `Everyone in ${team.name} can read it. Say what it is about; @mention who should answer, people and agents alike.`
						: "Say what it is about and @mention who should be in it, people and agents alike."}{" "}
					Its first line becomes its title; you can change it later.
				</p>
			</div>
			{problem && <p className="composer-problem">{problem}</p>}
			<Composer
				label="Message"
				startPicking
				pickerHead="Bring in"
				pickerKeys={["bring in", "close"]}
				onSend={async (text, mentioned) => {
					if (teamId && !team) {
						setProblem(
							users.data ? "This team could not be found." : "The team isn't available yet.",
						);
						return false;
					}
					const members = mentioned.filter((m) => !m.program);
					if (!team && mentioned.length === 0) {
						setProblem("@mention who should be in it.");
						return false;
					}
					const title = titleFrom(
						text,
						mentioned.map((m) => m.sourceText.slice(1)),
					);
					const made = await call("adjust_thread", {
						title,
						...(team ? { host: { kind: "team", id: team.id } } : {}),
						...(members.length ? { members: members.map((m) => m.id) } : {}),
					});
					if (!made.ok) {
						setProblem(made.problems[0]?.message ?? "It did not start.");
						return false;
					}
					const threadId = made.data.thread.id;
					const sent = await call("send_message", { threadId, text });
					if (!sent.ok) {
						await call("adjust_thread", { id: threadId, deleted: true });
						setProblem(sent.problems[0]?.message ?? "It did not send.");
						return false;
					}
					navigate(`/conversations/${threadId}`, { replace: true });
					return true;
				}}
			/>
		</section>
	);
}
