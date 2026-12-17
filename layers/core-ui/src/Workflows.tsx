import {
	DEFAULT_REVIEW_ROUNDS,
	type ObjectEventName,
	RUN_PROGRAMS,
	type RunProgram,
	type Step,
	type StepWho,
	type Task,
	type UserRow,
	type WorkflowView,
} from "@hyperidle/domain-model";
import { useState } from "react";
import { useNavigate } from "react-router";
import { call } from "./api";
import { Failed } from "./Failed";
import { cronOf, EVENT_CHOICES, type Often } from "./people-page";
import { programName, teamsOf } from "./sidebar-lists";
import { useAction } from "./useAction";
import {
	loopWords,
	startsWords,
	stepStates,
	stepsLine,
	whoName,
	workflowExamples,
} from "./workflow-page";

/**
 * WORKFLOWS — a team's repeatable ways of getting work done. A workflow is a calm stack of steps,
 * each a who and what it does; a review step sends the work back to the step it reviews. The team
 * page lists them, the workflow page builds one in place, and a task in a workflow shows where it
 * stands on the same stack.
 */

const NO_USERS: readonly UserRow[] = [];

const lowerFirst = (s: string): string => s.charAt(0).toLowerCase() + s.slice(1);

function namesOf(users: readonly UserRow[]): Map<string, string> {
	return new Map(users.map((u) => [u.id, u.name]));
}

/** A team's workflows, on the team page: a row each, and a way to add one. */
export function TeamWorkflows({
	teamId,
	you,
	users,
}: {
	teamId: string;
	you: string;
	users: readonly UserRow[];
}): React.ReactElement {
	const navigate = useNavigate();
	const workflows = useAction("search_workflows", { teamIds: [teamId] });
	const [examples, setExamples] = useState(false);
	const [problem, setProblem] = useState<string | null>(null);
	const names = namesOf(users);

	const add = async (input: Parameters<typeof call<"edit_workflow">>[1]) => {
		const r = await call("edit_workflow", input);
		if (!r.ok) {
			setProblem(r.problems[0]?.message ?? "That did not work.");
			return;
		}
		const made = r.data[0];
		if (made) navigate(`/workflows/${made.id}`);
	};

	return (
		<section className="wf-list" aria-label="Workflows">
			<h3>Workflows</h3>
			{workflows.problems && (
				<Failed
					what="Workflows"
					why={workflows.problems[0]?.message ?? ""}
					onRetry={workflows.reload}
				/>
			)}
			{(workflows.data ?? []).length > 0 && (
				<ul className="wf-rows">
					{(workflows.data ?? []).map((wf) => (
						<li key={wf.id}>
							<button
								type="button"
								className="wf-row"
								onClick={() => navigate(`/workflows/${wf.id}`)}
							>
								<span className="wf-row-name">{wf.name}</span>
								<span className="wf-row-steps">{stepsLine(wf.steps, names)}</span>
								<span className="wf-end">{wf.paused ? "Paused" : startsWords(wf)}</span>
							</button>
						</li>
					))}
				</ul>
			)}
			<div className="wf-adds">
				<button
					type="button"
					className="dlg-quiet wf-add"
					onClick={() =>
						void add({
							add: [
								{
									teamId,
									name: "New workflow",
									steps: [{ who: { type: "program", program: "claude" } }],
								},
							],
						})
					}
				>
					Add a workflow
				</button>
				<button
					type="button"
					className="wf-or"
					aria-expanded={examples}
					onClick={() => setExamples(!examples)}
				>
					or start from an example
				</button>
			</div>
			{examples && (
				<div className="chips wf-examples">
					{workflowExamples(teamId, you).map((x) => (
						<button key={x.title} type="button" onClick={() => void add({ add: [x.add] })}>
							{x.title}
						</button>
					))}
				</div>
			)}
			{problem && <p className="wf-problem">{problem}</p>}
		</section>
	);
}

/** One workflow: its name, what starts it, and its steps, all changed in place. */
export function WorkflowScreen({ id }: { id: string }): React.ReactElement {
	const navigate = useNavigate();
	const found = useAction("search_workflows", { ids: [id] });
	const users = useAction("search_users", {}, ["users"]);
	const [editing, setEditing] = useState<number | null>(null);
	const [trigger, setTrigger] = useState(false);
	const [naming, setNaming] = useState(false);
	const [problem, setProblem] = useState<string | null>(null);
	const wf = found.data?.[0];
	const everyone = users.data ?? NO_USERS;

	if (found.problems || (found.data && !wf))
		return (
			<section className="detail">
				<header className="detail-head">
					<span className="chip chip--quiet">Workflow</span>
				</header>
				<div className="detail-scroll">
					<Failed
						what="This workflow"
						why={found.problems?.[0]?.message ?? "It is gone."}
						onRetry={found.reload}
					/>
				</div>
			</section>
		);
	if (!wf) return <section className="detail" />;

	const names = namesOf(everyone);
	const team = teamsOf(everyone).find((t) => t.id === wf.teamId);
	const change = async (patch: Omit<ChangeInput, "id">): Promise<boolean> => {
		const r = await call("edit_workflow", { change: [{ id: wf.id, ...patch }] });
		setProblem(r.ok ? null : (r.problems[0]?.message ?? "That did not work."));
		found.reload();
		return r.ok;
	};
	const saveStep = async (i: number, step: Step | null) => {
		const steps =
			step === null
				? wf.steps.filter((_, j) => j !== i)
				: i < wf.steps.length
					? wf.steps.map((s, j) => (j === i ? step : s))
					: [...wf.steps, step];
		if (await change({ steps })) setEditing(null);
	};
	const remove = async () => {
		const r = await call("edit_workflow", { remove: [wf.id] });
		if (!r.ok) setProblem(r.problems[0]?.message ?? "That did not work.");
		else navigate(team ? `/teams/${encodeURIComponent(team.name)}` : "/work");
	};

	return (
		<section className="detail">
			<header className="detail-head">
				<span className="chip chip--quiet">Workflow</span>
				<span className="doc-state">{wf.paused ? "Paused" : "On"}</span>
			</header>
			<div className="detail-scroll">
				<article className="wf-page">
					{team && (
						<p className="wf-crumb">
							<button
								type="button"
								onClick={() => navigate(`/teams/${encodeURIComponent(team.name)}`)}
							>
								{team.name}
							</button>{" "}
							· Workflows
						</p>
					)}
					{naming ? (
						<NameEditor
							name={wf.name}
							onCancel={() => setNaming(false)}
							onSave={async (name) => {
								if (await change({ name })) setNaming(false);
							}}
						/>
					) : (
						<h1 className="page-title">
							<button type="button" className="wf-name" onClick={() => setNaming(true)}>
								{wf.name}
							</button>
						</h1>
					)}
					{trigger ? (
						<TriggerEditor
							wf={wf}
							onCancel={() => setTrigger(false)}
							onSave={async (patch) => {
								if (await change(patch)) setTrigger(false);
							}}
						/>
					) : (
						<p className="wf-when">
							{wf.event ? "Starts when " : "Starts "}
							<b>{lowerFirst(startsWords(wf))}</b>
							{!(wf.event || wf.schedule) && " on a task you pick"}
							<button type="button" className="dlg-quiet" onClick={() => setTrigger(true)}>
								Change
							</button>
						</p>
					)}

					<h3 className="wf-h">Steps</h3>
					<ol className="wf-steps">
						{wf.steps.map((step, i) => {
							const who = whoName(step.who, names);
							return editing === i ? (
								<StepEditor
									// biome-ignore lint/suspicious/noArrayIndexKey: a step is its place in the stack; steps have no id
									key={`edit-${i}`}
									n={i}
									steps={wf.steps}
									step={step}
									users={everyone}
									teamId={wf.teamId}
									onCancel={() => setEditing(null)}
									onSave={(s) => void saveStep(i, s)}
									onRemove={
										wf.steps.length > 1 && (i !== 0 || !wf.steps[1]?.review)
											? () => void saveStep(i, null)
											: undefined
									}
								/>
							) : (
								// biome-ignore lint/suspicious/noArrayIndexKey: a step is its place in the stack; steps have no id
								<li key={`${i}-${who}`}>
									<button type="button" className="wf-step" onClick={() => setEditing(i)}>
										<span className="wf-n">{i + 1}</span>
										<span className="wf-who">{who}</span>
										<span className="wf-what">
											{step.does ?? (step.review ? "Review it." : "")}
										</span>
										<span className="wf-end">
											{step.review && <span className="wf-loop">↺</span>}
											{loopWords(wf.steps, i, who)}
										</span>
									</button>
								</li>
							);
						})}
						{editing === wf.steps.length && (
							<StepEditor
								n={wf.steps.length}
								steps={wf.steps}
								step={null}
								users={everyone}
								teamId={wf.teamId}
								onCancel={() => setEditing(null)}
								onSave={(s) => void saveStep(wf.steps.length, s)}
							/>
						)}
					</ol>
					{editing === null && wf.steps.length < 10 && (
						<button
							type="button"
							className="dlg-quiet wf-add"
							onClick={() => setEditing(wf.steps.length)}
						>
							Add a step
						</button>
					)}
					{problem && <p className="wf-problem">{problem}</p>}
					<p className="wf-foot">
						<button
							type="button"
							className="dlg-quiet"
							onClick={() => void change({ paused: !wf.paused })}
						>
							{wf.paused ? "Turn it back on" : "Pause it"}
						</button>
						<button type="button" className="dlg-quiet" onClick={() => void remove()}>
							Remove this workflow
						</button>
					</p>
				</article>
			</div>
		</section>
	);
}

type ChangeInput = NonNullable<Parameters<typeof call<"edit_workflow">>[1]["change"]>[number];

function NameEditor({
	name,
	onCancel,
	onSave,
}: {
	name: string;
	onCancel: () => void;
	onSave: (name: string) => Promise<void>;
}) {
	const [value, setValue] = useState(name);
	return (
		<form
			className="wf-form wf-form--name"
			onSubmit={(e) => {
				e.preventDefault();
				if (value.trim()) void onSave(value.trim());
			}}
		>
			<input
				className="in"
				aria-label="Workflow name"
				value={value}
				onChange={(e) => setValue(e.target.value)}
			/>
			<div className="wf-btns">
				<button type="button" className="btn" onClick={onCancel}>
					Cancel
				</button>
				<button type="submit" className="btn btn--accent">
					Save
				</button>
			</div>
		</form>
	);
}

type Starts = "hand" | "time" | "event";
const DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const OFTEN: readonly Often[] = ["day", "week", "month"];
const EVENTS = EVENT_CHOICES.flatMap((c) =>
	c.does.map((d) => ({ key: `${c.about} ${d.words}`, event: d.event, filter: d.filter })),
);

/** What starts it: by hand, at a time, or when something happens in the team. */
function TriggerEditor({
	wf,
	onCancel,
	onSave,
}: {
	wf: WorkflowView;
	onCancel: () => void;
	onSave: (patch: Omit<ChangeInput, "id">) => Promise<void>;
}) {
	const [starts, setStarts] = useState<Starts>(wf.schedule ? "time" : wf.event ? "event" : "hand");
	const [often, setOften] = useState<Often | "current">(wf.schedule ? "current" : "week");
	const [day, setDay] = useState("Monday");
	const [time, setTime] = useState("09:00");
	const [eventKey, setEventKey] = useState(wf.event ? "current" : (EVENTS[0]?.key ?? ""));
	const save = () => {
		if (starts === "hand") return onSave({ event: null, schedule: null });
		if (starts === "time") {
			if (often === "current") return onCancel();
			return onSave({ schedule: cronOf(often, day, time) });
		}
		if (eventKey === "current") return onCancel();
		const picked = EVENTS.find((e) => e.key === eventKey);
		if (!picked) return Promise.resolve();
		return onSave({
			event: picked.event as ObjectEventName,
			filter: picked.filter ? { state: picked.filter.state as "done" } : null,
		});
	};
	return (
		<form
			className="wf-form"
			onSubmit={(e) => {
				e.preventDefault();
				void save();
			}}
		>
			<div className="wf-line">
				<span className="wf-l">Starts</span>
				<div className="chips">
					{(
						[
							["hand", "By hand"],
							["time", "At a time"],
							["event", "When something happens"],
						] as const
					).map(([k, words]) => (
						<button key={k} type="button" aria-pressed={starts === k} onClick={() => setStarts(k)}>
							{words}
						</button>
					))}
				</div>
			</div>
			{starts === "hand" && (
				<p className="wf-hint">On a task you pick, from the task's own page.</p>
			)}
			{starts === "time" && (
				<div className="in-row in-row--words">
					<select
						className="in"
						aria-label="How often"
						value={often}
						onChange={(e) => setOften(e.target.value as Often | "current")}
					>
						{wf.schedule && <option value="current">Keep {lowerFirst(startsWords(wf))}</option>}
						{OFTEN.map((x) => (
							<option key={x} value={x}>
								Every {x}
							</option>
						))}
					</select>
					{often === "week" && (
						<>
							<span>on</span>
							<select
								className="in"
								aria-label="Day"
								value={day}
								onChange={(e) => setDay(e.target.value)}
							>
								{DAYS.map((x) => (
									<option key={x}>{x}</option>
								))}
							</select>
						</>
					)}
					{often !== "current" && (
						<>
							<span>at</span>
							<input
								className="in in--time"
								type="time"
								required
								aria-label="Time"
								value={time}
								onChange={(e) => setTime(e.target.value)}
							/>
						</>
					)}
				</div>
			)}
			{starts === "event" && (
				<>
					<select
						className="in"
						aria-label="What happens"
						value={eventKey}
						onChange={(e) => setEventKey(e.target.value)}
					>
						{wf.event && <option value="current">Keep current event · {startsWords(wf)}</option>}
						{EVENTS.map((e) => (
							<option key={e.key}>{e.key}</option>
						))}
					</select>
					<p className="wf-hint">
						Each time, it makes a new task in the team and puts it through the steps.
					</p>
				</>
			)}
			<div className="wf-btns">
				<button type="button" className="btn" onClick={onCancel}>
					Cancel
				</button>
				<button type="submit" className="btn btn--accent">
					Save
				</button>
			</div>
		</form>
	);
}

/** Whom a step can name: the programs, the team's agents, and its people (who only review). */
function whoChoices(
	users: readonly UserRow[],
	teamId: string,
): { key: string; name: string; who: StepWho; person: boolean }[] {
	const here = users.filter(
		(u) =>
			u.role !== "system" &&
			u.status !== "retired" &&
			!u.run &&
			u.teams.some((t) => t.id === teamId),
	);
	return [
		...(Object.keys(RUN_PROGRAMS) as RunProgram[]).map((program) => ({
			key: `program:${program}`,
			name: programName(program),
			who: { type: "program", program } as const,
			person: false,
		})),
		...here
			.filter((u) => u.kind === "ai" && (u.status === "active" || u.status === "idle"))
			.map((u) => ({
				key: u.id,
				name: u.name,
				who: { type: "agent", agentId: u.id } as const,
				person: false,
			})),
		...here
			.filter((u) => u.kind === "human")
			.map((u) => ({
				key: u.id,
				name: u.name,
				who: { type: "person", userId: u.id } as const,
				person: true,
			})),
	];
}

function whoKey(who: StepWho): string {
	return who.type === "program"
		? `program:${who.program}`
		: who.type === "agent"
			? who.agentId
			: who.userId;
}

/** A step, opened in place: who, what it does, and whether it reviews the step before. */
function StepEditor({
	n,
	steps,
	step,
	users,
	teamId,
	onCancel,
	onSave,
	onRemove,
}: {
	n: number;
	steps: readonly Step[];
	step: Step | null;
	users: readonly UserRow[];
	teamId: string;
	onCancel: () => void;
	onSave: (step: Step) => void;
	onRemove?: () => void;
}) {
	const choices = whoChoices(users, teamId);
	const [key, setKey] = useState(step ? whoKey(step.who) : (choices[0]?.key ?? ""));
	const [does, setDoes] = useState(step?.does ?? "");
	const [review, setReview] = useState(step ? Boolean(step.review) : n > 0);
	const [rounds, setRounds] = useState(step?.rounds ?? DEFAULT_REVIEW_ROUNDS);
	const picked = choices.find((c) => c.key === key);
	const first = n === 0;
	const reviews = !first && (review || Boolean(picked?.person));
	const draft: Step | null = picked
		? {
				who: picked.who,
				...(reviews ? { review: true } : {}),
				...(does.trim() ? { does: does.trim() } : {}),
				...(reviews && rounds !== DEFAULT_REVIEW_ROUNDS ? { rounds } : {}),
			}
		: null;
	const preview = draft ? [...steps.slice(0, n), draft, ...steps.slice(n + 1)] : steps;
	return (
		<li className="wf-edit">
			<span className="wf-n">{n + 1}</span>
			<form
				className="wf-form"
				onSubmit={(e) => {
					e.preventDefault();
					if (draft) onSave(draft);
				}}
			>
				<div className="wf-line">
					<span className="wf-l">Who</span>
					<div className="chips">
						{choices
							.filter((c) => !(first && c.person))
							.map((c) => (
								<button
									key={c.key}
									type="button"
									aria-pressed={c.key === key}
									onClick={() => setKey(c.key)}
								>
									{c.name}
								</button>
							))}
					</div>
				</div>
				<label className="wf-line">
					<span className="wf-l">Does</span>
					<input
						className="in"
						value={does}
						placeholder={reviews ? "Review it." : "What this step does, in a line"}
						onChange={(e) => setDoes(e.target.value)}
					/>
				</label>
				{!first && (
					<div className="wf-line">
						<span className="wf-l" />
						<span className="wf-check">
							<label>
								<input
									type="checkbox"
									checked={reviews}
									disabled={Boolean(picked?.person)}
									onChange={(e) => setReview(e.target.checked)}
								/>{" "}
								Reviews the work above
							</label>
							{reviews && picked && !picked.person && (
								<select
									className="in"
									aria-label="Times it can send back"
									value={rounds}
									onChange={(e) => setRounds(Number(e.target.value))}
								>
									{[1, 2, 3, 4, 5, 6, 7, 8, 9, 10].map((x) => (
										<option key={x} value={x}>
											up to {x} {x === 1 ? "time" : "times"}
										</option>
									))}
								</select>
							)}
							{reviews && draft && (
								<span className="wf-end">
									<span className="wf-loop">↺</span>
									{loopWords(preview, n, picked?.name ?? "").replace(/ · up to \d+ times?$/, "")}
								</span>
							)}
						</span>
					</div>
				)}
				{picked?.person && <p className="wf-hint">A person only reviews.</p>}
				<div className="wf-btns">
					{onRemove && (
						<button type="button" className="dlg-quiet wf-remove" onClick={onRemove}>
							Remove this step
						</button>
					)}
					<button type="button" className="btn" onClick={onCancel}>
						Cancel
					</button>
					<button type="submit" className="btn btn--accent" disabled={!draft}>
						{step ? "Save" : "Add step"}
					</button>
				</div>
			</form>
		</li>
	);
}

/**
 * A task's workflow on its own page: the line under its title and where it stands on each step.
 * A task outside a workflow offers its team's workflows instead.
 */
export function TaskWorkflow({
	task,
	users,
	onStart,
}: {
	task: Task;
	users: readonly UserRow[];
	onStart: (workflowId: string) => void;
}): React.ReactElement | null {
	const navigate = useNavigate();
	const workflows = useAction("search_workflows", { teamIds: [task.teamId] }, [`task:${task.id}`]);
	const [picking, setPicking] = useState(false);
	const all = workflows.data ?? [];
	const wf = task.workflowId ? all.find((w) => w.id === task.workflowId) : undefined;
	if (!task.workflowId) {
		if (all.length === 0 || task.state === "done" || task.state === "killed") return null;
		return picking ? (
			<div className="chips wf-start">
				{all.map((w) => (
					<button
						key={w.id}
						type="button"
						onClick={() => {
							setPicking(false);
							onStart(w.id);
						}}
					>
						{w.name}
					</button>
				))}
				<button type="button" onClick={() => setPicking(false)}>
					Cancel
				</button>
			</div>
		) : (
			<button type="button" className="dlg-quiet wf-start" onClick={() => setPicking(true)}>
				Put it through a workflow
			</button>
		);
	}
	if (!wf) return null;
	const names = namesOf(users);
	const states = stepStates(wf.steps, task);
	const at = Math.min((task.workflowStep ?? 0) + 1, wf.steps.length);
	return (
		<section className="wf-task" aria-label="Workflow">
			<p className="wf-when">
				Workflow{" "}
				<button type="button" className="wf-link" onClick={() => navigate(`/workflows/${wf.id}`)}>
					{wf.name}
				</button>{" "}
				· {task.state === "done" ? "done" : `step ${at} of ${wf.steps.length}`}
			</p>
			<ol className="wf-steps">
				{wf.steps.map((step, i) => {
					const s = states[i];
					return (
						<li
							// biome-ignore lint/suspicious/noArrayIndexKey: a step is its place in the stack; steps have no id
							key={`${i}-${whoKey(step.who)}`}
							className={`wf-step wf-step--${s?.state ?? "later"}`}
						>
							<span className="wf-n">{i + 1}</span>
							<span className="wf-who">{whoName(step.who, names)}</span>
							<span className="wf-what">{step.does ?? (step.review ? "Review it." : "")}</span>
							<span className="wf-end">
								{step.review && (
									<span className="wf-loop" aria-hidden="true">
										↺
									</span>
								)}
								{s?.end}
							</span>
						</li>
					);
				})}
			</ol>
		</section>
	);
}
