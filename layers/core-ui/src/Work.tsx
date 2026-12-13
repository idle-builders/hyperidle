/**
 * The work landing page: shown at /work when no task is picked yet.
 * Normally the sidebar redirects to the first open task immediately; this
 * page appears briefly during load, or stays when there are no tasks yet.
 */
import type React from "react";

/** The message shown when no task is open. */
export function workLandingText(): string {
	return "Tasks and their progress show up here.";
}

/** Shown at /work with no task id: a brief plain line matching the conversations empty-state. */
export function WorkLanding(): React.ReactElement {
	return (
		<section className="detail">
			<div className="detail-scroll">
				<p className="nav-empty">{workLandingText()}</p>
			</div>
		</section>
	);
}
