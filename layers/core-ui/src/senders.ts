import { initials, programMark } from "./sidebar-lists";

interface Sender {
	readonly name: string;
	readonly human: boolean;
	readonly run?: boolean;
	readonly status?: string;
	readonly program?: string | null;
	readonly discipline?: string | null;
}

/** How a message's sender shows in a thread: the props `Msg` takes for them. */
export interface SenderLook {
	readonly who: string;
	readonly human: boolean;
	/** A run's program, so its avatar shows which one. */
	readonly program: string | null;
	readonly name: string;
	/** A run's discipline, and "ended" once it is retired. */
	readonly about: string;
}

/**
 * Each sender of a thread, as the thread shows them. Every @claude starts a new run with the same
 * name, so when two runs of one name spoke here they are numbered in the order they first spoke.
 */
export function senderLooks(
	senderIds: readonly string[],
	people: ReadonlyMap<string, Sender>,
	you: string,
): (id: string) => SenderLook {
	const runsByName = new Map<string, string[]>();
	for (const id of new Set(senderIds)) {
		const p = people.get(id);
		if (!p?.run) continue;
		runsByName.set(p.name, [...(runsByName.get(p.name) ?? []), id]);
	}
	return (id) => {
		const p = people.get(id);
		const name = p?.name ?? "";
		const same = p?.run ? (runsByName.get(name) ?? []) : [];
		return {
			who: p?.run && p.program ? programMark(p.program) : initials(name),
			human: p?.human ?? false,
			program: p?.run ? (p.program ?? null) : null,
			name: id === you ? "You" : same.length > 1 ? `${name} #${same.indexOf(id) + 1}` : name,
			about: p?.run
				? [p.discipline, p.status === "retired" ? "ended" : null].filter(Boolean).join(" · ")
				: "",
		};
	};
}
