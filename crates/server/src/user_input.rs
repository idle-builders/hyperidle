//! JSON input validation for edit_user, matching EditUserInputSchema.
use crate::input::{Field, Rule, Rule::*, check};
use serde_json::Value;

const EVENTS: &[&str] = &[
    "task.created",
    "task.changed",
    "thread.created",
    "thread.message",
    "thread.changed",
    "document.created",
    "document.changed",
    "user.created",
    "user.changed",
    "review.raised_for_me",
    "mention.of_me",
    "started.done_or_stuck",
    "followed.changed",
];

const IDS: Rule = Array(&Nonempty, false);
const EDGE: Rule = Object(
    &[
        Field("mechanism", Enum(&["direct", "discipline", "team"]), true),
        Field("target", Nonempty, true),
    ],
    true,
);
const ADD_FOLLOW: Rule = Object(
    &[
        Field("event", Enum(EVENTS), false),
        Field("objectId", Nonempty, false),
        Field("paused", Boolean, false),
    ],
    true,
);
const CHANGE_FOLLOW: Rule = Object(
    &[Field("id", Nonempty, true), Field("paused", Boolean, false)],
    true,
);
const EDIT_USER: Rule = Object(
    &[
        Field("id", Nonempty, false),
        Field("kind", Enum(&["human", "ai"]), false),
        Field("name", String, false),
        Field("role", String, false),
        Field("discipline", Nullable(&String), false),
        Field("what", Nullable(&String), false),
        Field("avatarUrl", Nullable(&String), false),
        Field(
            "status",
            Enum(&["active", "idle", "inactive", "retired"]),
            false,
        ),
        Field("health", Nullable(&String), false),
        Field("teams", IDS, false),
        Field("ownerUserId", Nonempty, false),
        Field("agentCategory", Enum(&["team", "individual"]), false),
        Field("run", Boolean, false),
        Field("identity", Nullable(&String), false),
        Field(
            "edges",
            Object(
                &[
                    Field("add", Array(&EDGE, false), false),
                    Field("remove", IDS, false),
                ],
                true,
            ),
            false,
        ),
        Field(
            "follows",
            Object(
                &[
                    Field("add", Array(&ADD_FOLLOW, false), false),
                    Field("change", Array(&CHANGE_FOLLOW, false), false),
                    Field("remove", IDS, false),
                ],
                true,
            ),
            false,
        ),
        Field(
            "inbox",
            Object(
                &[Field("seen", AllOr(&IDS), false), Field("read", IDS, false)],
                true,
            ),
            false,
        ),
        Field("key", Literal("new"), false),
        Field("defaultRunnerFor", Nonempty, false),
    ],
    true,
);

pub fn parse(input: Value) -> Result<Value, Vec<Value>> {
    check(EDIT_USER, &input).map(|()| input)
}
