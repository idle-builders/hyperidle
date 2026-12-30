use crate::input::{Field, Rule, Rule::*, parse_fields};
use crate::task_input::TASK_STATES;
use serde_json::Value;

const WHO: Rule = Discriminated(
    "type",
    &[
        (
            "program",
            Object(
                &[
                    Field("type", Enum(&["program"]), true),
                    Field("program", Nonempty, true),
                ],
                true,
            ),
        ),
        (
            "agent",
            Object(
                &[
                    Field("type", Enum(&["agent"]), true),
                    Field("agentId", Nonempty, true),
                ],
                true,
            ),
        ),
        (
            "person",
            Object(
                &[
                    Field("type", Enum(&["person"]), true),
                    Field("userId", Nonempty, true),
                ],
                true,
            ),
        ),
    ],
);

const EVENTS: Rule = Enum(&[
    "task.created",
    "task.changed",
    "thread.created",
    "thread.message",
    "thread.changed",
    "document.created",
    "document.changed",
    "user.created",
    "user.changed",
]);

const FILTER: Rule = Object(
    &[
        Field("objectId", Nonempty, false),
        Field("state", TASK_STATES, false),
        Field("step", Nonempty, false),
    ],
    true,
);

const STEP: Rule = Object(
    &[
        Field("id", Nonempty, false),
        Field("who", WHO, true),
        Field("event", EVENTS, false),
        Field("filter", FILTER, false),
        Field("schedule", Nonempty, false),
        Field("prompt", String, false),
    ],
    true,
);

const STEPS: Rule = List(&STEP, 1, 20);

const ADD: Rule = Object(
    &[
        Field("teamId", Nonempty, true),
        Field("name", Nonempty, true),
        Field("paused", Boolean, false),
        Field("steps", STEPS, true),
    ],
    true,
);

const CHANGE: Rule = Object(
    &[
        Field("id", Nonempty, true),
        Field("name", Nonempty, false),
        Field("paused", Boolean, false),
        Field("steps", STEPS, false),
    ],
    true,
);

const EDIT: Rule = Object(
    &[
        Field("add", Array(&ADD, false), false),
        Field("change", Array(&CHANGE, false), false),
        Field("remove", Array(&Nonempty, false), false),
        Field("run", Array(&Nonempty, false), false),
    ],
    true,
);

pub fn parse(input: Value) -> Result<Value, Vec<Value>> {
    parse_fields(EDIT, input)
}
