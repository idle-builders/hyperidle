import {
	type ObjectEventName,
	RUN_PROGRAMS,
	type RunProgram,
	type StepInput,
	type StepWho,
	type Task,
	type TaskState,
	type UserRow,
	type WorkflowStepView,
	type WorkflowView,
} from "@hyperidle/domain-model";
import { useState } from "react";
import { useNavigate } from "react-router";
import { call } from "./api";
import { Failed } from "./Failed";
import { cronOf, EVENT_CHOICES, type Often, STATE_WORDS } from "./people-page";
import { programName, teamsOf } from "./sidebar-lists";
import { useAction } from "./useAction";
import { loopWords, startsWords, stepsLine, whoName, workflowExamples } from "./workflow-page";

/**
 * WORKFLOWS — a team's chains of routines. Each step is a routine: what starts it, who does it and
 * what it is told. The team page lists them; the workflow page is a calm stack of steps, each
 * changed in place; a loop is only a step's trigger pointing back, shown at the end of the row it
 * points from.
 */

const NO_USERS: readonly UserRow[] = [];
const namesOf = (users: readonly UserRow[]): Map<string, string> =>
	new Map(users.map((u) => [u.id, u.name]));

type EditInput = Parameters<typeof call<"edit_workflow">>[1];

/** A step as edit_workflow takes it back, keeping its id and leaving its prompt as it is. */
function asInput(s: WorkflowStepView): StepInput {
	return {
		id: s.id,
		who: s.who,
		...(s.event ? { event: s.event } : {}),
		...(s.filter ? { filter: s.filter } : {}),
		...(s.schedule ? { schedule: s.schedule } : {}),
	};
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
	const [saving, setSaving] = useState(false);
	const [problem, setProblem] = useState<string | null>(null);
	const names = namesOf(users);

	const add = async (input: EditInput) => {
		setSaving(true);
		setProblem(null);
		try {
			const r = await call("edit_workflow", input);
			if (!r.ok) return setProblem(r.problems[0]?.message ?? "Could not add the workflow.");
			const made = r.data[0];
			if (made) navigate(`/workflows/${made.id}`);
		} catch {
			setProblem("Could not add the workflow.");
		} finally {
			setSaving(false);
		}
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
					{(workflows.data ?? []).map((wf) => {
						const triggers = wf.steps.filter((s) => !s.filter?.step && (s.event || s.schedule));
						const first = triggers[0];
						return (
							<li key={wf.id}>
								<button
									type="button"
									className="wf-row"
									onClick={() => navigate(`/workflows/${wf.id}`)}
								>
									<span className="wf-row-name">{wf.name}</span>
									<span className="wf-row-steps">{stepsLine(wf.steps, names)}</span>
									<span className="wf-end">
										{wf.paused
											? "Paused"
											: triggers.length > 1
												? "Multiple triggers"
												: first
													? startsWords(first, wf.steps)
													: "By hand"}
									</span>
								</button>
							</li>
						);
					})}
				</ul>
			)}
			<div className="wf-adds">
				<button
					type="button"
					className="dlg-quiet wf-add"
					disabled={saving}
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
					{workflowExamples(teamId, you, () => crypto.randomUUID()).map((x) => (
						<button
							key={x.title}
							type="button"
							disabled={saving}
							onClick={() => void add({ add: [x.add] })}
						>
							{x.title}
						</button>
					))}
				</div>
			)}
			{problem && <p className="wf-problem">{problem}</p>}
		</section>
	);
}

/** One workflow: its name and its steps, each changed in place. */
export function WorkflowScreen({ id }: { id: string }): React.ReactElement {
	const navigate = useNavigate();
	const found = useAction("search_workflows", { ids: [id] });
	const users = useAction("search_users", {}, ["users"]);
	const [editing, setEditing] = useState<number | null>(null);
	const [naming, setNaming] = useState(false);
	const [problem, setProblem] = useState<string | null>(null);
	const [ran, setRan] = useState<string | null>(null);
	const [saved, setSaved] = useState<WorkflowView | null>(null);
	const [saving, setSaving] = useState(false);
	const wf = saved ?? found.data?.[0];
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
	const teamHref = team ? `/teams/${encodeURIComponent(team.name)}` : "/work";
	const edit = async (input: EditInput): Promise<boolean> => {
		setSaving(true);
		setProblem(null);
		try {
			const r = await call("edit_workflow", input);
			if (!r.ok) {
				setProblem(r.problems[0]?.message ?? "Could not update the workflow.");
				return false;
			}
			if (r.data[0]) setSaved(r.data[0]);
			return true;
		} catch {
			setProblem("Could not update the workflow.");
			return false;
		} finally {
			setSaving(false);
		}
	};
	const saveSteps = async (steps: StepInput[]) => {
		if (await edit({ change: [{ id: wf.id, steps }] })) setEditing(null);
	};
	const putStep = (i: number, step: StepInput | null) => {
		const kept = wf.steps.map(asInput);
		if (step === null) return saveSteps(kept.filter((_, j) => j !== i));
		return saveSteps(i < kept.length ? kept.map((s, j) => (j === i ? step : s)) : [...kept, step]);
	};

	return (
		<section className="detail">
			<header className="detail-head">
				<span className="chip chip--quiet">Workflow</span>
				<span className="doc-state">{wf.paused ? "Paused" : "On"}</span>
			</header>
			<div className="detail-scroll">
				<article className="wf-page">
					<p className="wf-crumb">
						<button type="button" onClick={() => navigate(teamHref)}>
							{team?.name ?? "Team"}
						</button>{" "}
						· Workflows
					</p>
					{naming ? (
						<NameEditor
							name={wf.name}
							saving={saving}
							onCancel={() => setNaming(false)}
							onSave={async (name) => {
								if (await edit({ change: [{ id: wf.id, name }] })) setNaming(false);
							}}
						/>
					) : (
						<h1 className="page-title">
							<button
								type="button"
								className="wf-name"
								disabled={saving}
								onClick={() => setNaming(true)}
							>
								{wf.name}
							</button>
						</h1>
					)}
					<h3 className="wf-h">Steps</h3>
					<ol className="wf-steps">
						{wf.steps.map((step, i) =>
							editing === i ? (
								<StepEditor
									key={step.id}
									n={i}
									wf={wf}
									step={step}
									users={everyone}
									saving={saving}
									onCancel={() => setEditing(null)}
									onSave={(s) => void putStep(i, s)}
									onRemove={wf.steps.length > 1 ? () => void putStep(i, null) : undefined}
									onRun={async () => {
										if (await edit({ run: [step.id] })) {
											setRan(step.id);
											setEditing(null);
										}
									}}
								/>
							) : (
								<li key={step.id}>
									<button
										type="button"
										className="wf-step"
										disabled={saving}
										onClick={() => setEditing(i)}
									>
										<span className="wf-on">{startsWords(step, wf.steps)}</span>
										<span className="wf-n">{i + 1}</span>
										<span className="wf-who">{whoName(step.who, names)}</span>
										<span className="wf-what">{step.prompt || "No prompt yet."}</span>
										<span className="wf-end">
											{loopWords(wf.steps, i) ? (
												<>
													<span className="wf-loop">↺</span>
													{loopWords(wf.steps, i)}
													{ran === step.id && " · Started"}
												</>
											) : (
												ran === step.id && "Started"
											)}
										</span>
									</button>
								</li>
							),
						)}
						{editing === wf.steps.length && (
							<StepEditor
								n={wf.steps.length}
								wf={wf}
								step={null}
								users={everyone}
								saving={saving}
								onCancel={() => setEditing(null)}
								onSave={(s) => void putStep(wf.steps.length, s)}
							/>
						)}
					</ol>
					{editing === null && wf.steps.length < 20 && (
						<button
							type="button"
							className="dlg-quiet wf-add"
							disabled={saving}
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
							disabled={saving}
							onClick={() => void edit({ change: [{ id: wf.id, paused: !wf.paused }] })}
						>
							{wf.paused ? "Turn it back on" : "Pause it"}
						</button>
						<button
							type="button"
							className="dlg-quiet"
							disabled={saving}
							onClick={async () => {
								if (await edit({ remove: [wf.id] })) navigate(teamHref);
							}}
						>
							Remove this workflow
						</button>
					</p>
				</article>
			</div>
		</section>
	);
}

function NameEditor({
	name,
	saving,
	onCancel,
	onSave,
}: {
	name: string;
	saving: boolean;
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
			<fieldset className="wf-fields" disabled={saving}>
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
			</fieldset>
		</form>
	);
}

type Starts = "hand" | "time" | "event" | "step";
const DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const OFTEN: readonly Often[] = ["day", "week", "month"];
const EVENTS = EVENT_CHOICES.flatMap((c) =>
	c.does.map((d) => ({ key: `${c.about} ${d.words}`, event: d.event, filter: d.filter })),
);
/** The task states a step can wait for on another step's task, most used first. */
const STEP_STATES: readonly TaskState[] = ["done", "killed", "review", "blocked", "in_progress"];

/** Whom a step can name: the programs, the team's agents, and its people. */
function whoChoices(
	users: readonly UserRow[],
	teamId: string,
): { key: string; name: string; who: StepWho }[] {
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
		})),
		...here
			.filter((u) => u.kind === "ai" && u.status !== "inactive")
			.map((u) => ({ key: u.id, name: u.name, who: { type: "agent", agentId: u.id } as const })),
		...here
			.filter((u) => u.kind === "human")
			.map((u) => ({ key: u.id, name: u.name, who: { type: "person", userId: u.id } as const })),
	];
}

function whoKey(who: StepWho): string {
	return who.type === "program"
		? `program:${who.program}`
		: who.type === "agent"
			? who.agentId
			: who.userId;
}

/** A step, opened in place: what starts it, who does it, and what it is told. */
function StepEditor({
	n,
	wf,
	step,
	users,
	saving,
	onCancel,
	onSave,
	onRemove,
	onRun,
}: {
	n: number;
	wf: WorkflowView;
	step: WorkflowStepView | null;
	users: readonly UserRow[];
	saving: boolean;
	onCancel: () => void;
	onSave: (step: StepInput) => void;
	onRemove?: () => void;
	onRun?: () => void;
}) {
	const choices = whoChoices(users, wf.teamId);
	if (step && !choices.some((choice) => choice.key === whoKey(step.who))) {
		choices.push({ key: whoKey(step.who), who: step.who, name: whoName(step.who, namesOf(users)) });
	}
	const sources = wf.steps.filter((s) => s.id !== step?.id || step.filter?.step === s.id);
	const before = n > 0 ? wf.steps[n - 1] : undefined;
	const [key, setKey] = useState(step ? whoKey(step.who) : (choices[0]?.key ?? ""));
	const [prompt, setPrompt] = useState(step?.prompt ?? "");
	const [starts, setStarts] = useState<Starts>(
		step?.filter?.step
			? "step"
			: step?.schedule
				? "time"
				: step?.event
					? "event"
					: !step && before
						? "step"
						: "hand",
	);
	const [often, setOften] = useState<Often | "current">(step?.schedule ? "current" : "week");
	const [day, setDay] = useState("Monday");
	const [time, setTime] = useState("09:00");
	const matchingEvent = EVENTS.find(
		(e) => e.event === step?.event && e.filter?.state === step.filter?.state,
	);
	const currentEvent =
		step?.event && !step.filter?.step && (!matchingEvent || step.filter?.objectId);
	const [eventKey, setEventKey] = useState(
		currentEvent ? "current" : (matchingEvent?.key ?? EVENTS[0]?.key ?? ""),
	);
	const [afterStep, setAfterStep] = useState(
		step?.filter?.step ?? before?.id ?? sources[0]?.id ?? "",
	);
	const [afterState, setAfterState] = useState<TaskState | "">(
		step?.filter?.step ? (step.filter.state ?? "") : "done",
	);
	const states = Object.keys(STATE_WORDS) as TaskState[];
	const stepStates =
		step?.filter?.state && !STEP_STATES.includes(step.filter.state) ? states : STEP_STATES;
	const picked = choices.find((c) => c.key === key);

	const trigger = (): Pick<StepInput, "event" | "filter" | "schedule"> | null => {
		if (starts === "hand") return {};
		if (starts === "time") {
			if (often === "current") return step?.schedule ? { schedule: step.schedule } : null;
			return time ? { schedule: cronOf(often, day, time) } : null;
		}
		if (starts === "step") {
			if (!afterStep) return null;
			if (step?.filter?.step === afterStep && (step.filter.state ?? "") === afterState) {
				return { event: "task.changed", filter: step.filter };
			}
			return {
				event: "task.changed",
				filter: { step: afterStep, ...(afterState ? { state: afterState } : {}) },
			};
		}
		if (
			step?.event &&
			!step.filter?.step &&
			(eventKey === "current" || (!currentEvent && eventKey === matchingEvent?.key))
		)
			return { event: step.event, ...(step.filter ? { filter: step.filter } : {}) };
		const e = EVENTS.find((x) => x.key === eventKey);
		if (!e) return null;
		return {
			event: e.event as ObjectEventName,
			...(e.filter ? { filter: { state: e.filter.state as TaskState } } : {}),
		};
	};
	const selectedTrigger = trigger();
	const draft =
		picked && selectedTrigger
			? {
					...(step ? { id: step.id } : {}),
					who: picked.who,
					...selectedTrigger,
					...(prompt === (step?.prompt ?? "") ? {} : { prompt }),
				}
			: null;
	const changed = step && draft && JSON.stringify(draft) !== JSON.stringify(asInput(step));
	const stepNumber = (id: string) => wf.steps.findIndex((s) => s.id === id) + 1;
	const linked = step && wf.steps.some((s) => s.id !== step.id && s.filter?.step === step.id);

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
				<fieldset className="wf-fields" disabled={saving}>
					<div className="wf-line">
						<span className="wf-l">Starts</span>
						<div className="chips">
							{(
								[
									["hand", "By hand"],
									["step", "After a step"],
									["time", "At a time"],
									["event", "When something happens"],
								] as const
							)
								.filter(([k]) => k !== "step" || sources.length > 0)
								.map(([k, words]) => (
									<button
										key={k}
										type="button"
										aria-pressed={starts === k}
										onClick={() => setStarts(k)}
									>
										{words}
									</button>
								))}
						</div>
					</div>
					{starts === "step" && (
						<div className="wf-line">
							<span className="wf-l" />
							<div className="in-row in-row--words">
								<span>When</span>
								<select
									className="in"
									aria-label="Which step"
									value={afterStep}
									onChange={(e) => setAfterStep(e.target.value)}
								>
									{sources.map((s) => (
										<option key={s.id} value={s.id}>
											step {stepNumber(s.id)}
										</option>
									))}
								</select>
								<select
									className="in"
									aria-label="Becomes"
									value={afterState}
									onChange={(e) => setAfterState(e.target.value as TaskState | "")}
								>
									{step?.filter?.step && !step.filter.state && <option value="">changes</option>}
									{stepStates.map((s) => (
										<option key={s} value={s}>
											is {STATE_WORDS[s]}
										</option>
									))}
								</select>
							</div>
						</div>
					)}
					{starts === "time" && (
						<div className="wf-line">
							<span className="wf-l" />
							<div className="in-row in-row--words">
								<select
									className="in"
									aria-label="How often"
									value={often}
									onChange={(e) => setOften(e.target.value as Often | "current")}
								>
									{step?.schedule && <option value="current">{startsWords(step, wf.steps)}</option>}
									{OFTEN.map((x) => (
										<option key={x} value={x}>
											{x === "month" ? "Every month on day 1" : `Every ${x}`}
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
											aria-label="Time (UTC)"
											value={time}
											onChange={(e) => setTime(e.target.value)}
										/>
										<span>UTC</span>
									</>
								)}
							</div>
						</div>
					)}
					{starts === "event" && (
						<div className="wf-line">
							<span className="wf-l" />
							<select
								className="in"
								aria-label="What happens"
								value={eventKey}
								onChange={(e) => setEventKey(e.target.value)}
							>
								{currentEvent && <option value="current">{startsWords(step, wf.steps)}</option>}
								{EVENTS.map((e) => (
									<option key={e.key}>{e.key}</option>
								))}
							</select>
						</div>
					)}
					<div className="wf-line">
						<span className="wf-l">Who</span>
						<div className="chips">
							{choices.map((c) => (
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
					<label className="wf-line wf-line--top">
						<span className="wf-l">Prompt</span>
						<textarea
							className="in wf-prompt"
							rows={3}
							value={prompt}
							placeholder="What this step does. Its task says what started it."
							onChange={(e) => setPrompt(e.target.value)}
						/>
					</label>
					<div className="wf-btns">
						{onRemove && !linked && (
							<button type="button" className="dlg-quiet wf-remove" onClick={onRemove}>
								Remove this step
							</button>
						)}
						{onRun && (
							<button
								type="button"
								className="dlg-quiet"
								disabled={!draft || Boolean(changed)}
								onClick={onRun}
							>
								{changed ? "Save to run" : "Run it now"}
							</button>
						)}
						<button type="button" className="btn" onClick={onCancel}>
							Cancel
						</button>
						<button type="submit" className="btn btn--accent" disabled={!draft}>
							{step ? "Save" : "Add step"}
						</button>
					</div>
					{linked && (
						<p className="wf-hint">
							Change the steps that start after this one before removing it.
						</p>
					)}
				</fieldset>
			</form>
		</li>
	);
}

/** On a task a workflow made: which workflow and step, one click from the workflow. */
export function TaskWorkflow({ task }: { task: Task }): React.ReactElement | null {
	const navigate = useNavigate();
	const found = useAction(
		"search_workflows",
		task.workflowId ? { ids: [task.workflowId] } : { ids: [] },
	);
	const wf = found.data?.[0];
	if (!(task.workflowId && wf)) return null;
	const n = wf.steps.findIndex((s) => s.id === task.workflowStepId) + 1;
	return (
		<p className="wf-made">
			{n > 0 ? `Step ${n} of ${wf.steps.length} of ` : "A removed step of "}
			<button type="button" className="wf-link" onClick={() => navigate(`/workflows/${wf.id}`)}>
				{wf.name}
			</button>
		</p>
	);
}
