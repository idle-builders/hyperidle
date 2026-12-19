/** The pieces a thread is made of, shared by every screen that shows one. */
export function Avatar({
	who,
	human,
	program,
}: {
	who: string;
	human?: boolean;
	/** A run's program: each program's runs have their own look. */
	program?: string | null;
}) {
	const look = human ? " avatar--human" : program ? ` avatar--${program}` : "";
	return <span className={`avatar${look}`}>{who}</span>;
}

export function Msg({
	who,
	human,
	program,
	name,
	about,
	at,
	onWhoClick,
	children,
}: {
	who: string;
	human?: boolean;
	program?: string | null;
	name: string;
	/** A few words after the name: a run's discipline, or that it ended. */
	about?: string;
	at: string;
	/** When set, the sender name becomes a button — used for agents and runs to open their page. */
	onWhoClick?: () => void;
	children: React.ReactNode;
}) {
	return (
		<article className="msg">
			<Avatar who={who} human={human} program={program} />
			<div>
				<div className="msg-who">
					{onWhoClick ? (
						<button type="button" className="msg-name msg-name--link" onClick={onWhoClick}>
							{name}
						</button>
					) : (
						<span className="msg-name">{name}</span>
					)}
					{about && <span className="meta">{about}</span>}
					<span className="meta">{at}</span>
				</div>
				<div className="msg-body">{children}</div>
			</div>
		</article>
	);
}

export function Event({ children }: { children: React.ReactNode }) {
	return (
		<div className="event">
			<span>{children}</span>
			<span className="event-line" />
		</div>
	);
}
