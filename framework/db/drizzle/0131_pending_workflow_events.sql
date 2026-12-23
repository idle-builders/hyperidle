-- A committed change can wake several steps. Each delivery is consumed in the
-- transaction that creates its task. Historical changes start with no deliveries.
CREATE TABLE pending_workflow_events (
    change_id text NOT NULL REFERENCES changes(id) ON DELETE CASCADE,
    step_id text NOT NULL REFERENCES workflow_steps(id) ON DELETE CASCADE,
    sequence bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    retry_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (change_id, step_id)
);
--> statement-breakpoint
CREATE INDEX pending_workflow_events_order ON pending_workflow_events(retry_at, sequence);
--> statement-breakpoint
CREATE INDEX pending_workflow_events_step ON pending_workflow_events(step_id);
