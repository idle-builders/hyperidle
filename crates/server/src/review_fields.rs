use crate::input::{Field, Rule, Rule::*};

const ID: Rule = TextLimit(64, true);

const SPOT: Rule = Discriminated(
    "kind",
    &[
        (
            "element",
            Object(&[Field("selector", TextLimit(512, true), true)], false),
        ),
        (
            "line",
            Object(
                &[
                    Field("file", TextLimit(512, true), true),
                    Field("line", Positive, true),
                    Field("removed", Boolean, false),
                ],
                false,
            ),
        ),
        (
            "region",
            Object(
                &[
                    Field("x", Fraction, true),
                    Field("y", Fraction, true),
                    Field("w", Fraction, true),
                    Field("h", Fraction, true),
                ],
                false,
            ),
        ),
        (
            "figure",
            Object(&[Field("label", TextLimit(128, true), true)], false),
        ),
        (
            "range",
            Object(
                &[
                    Field("start", Integer { min: 0, max: None }, true),
                    Field("end", Positive, true),
                ],
                false,
            ),
        ),
        ("item", Object(&[Field("item", ID, true)], false)),
    ],
);

pub const ANCHOR: Rule = Object(
    &[
        Field("id", ID, true),
        Field("part", ID, true),
        Field("label", TextLimit(128, true), true),
        Field("spot", SPOT, false),
        Field("review", Nonempty, false),
    ],
    false,
);

const FLAG: Rule = Object(
    &[
        Field("id", ID, true),
        Field("part", ID, true),
        Field("label", TextLimit(128, true), true),
        Field("spot", SPOT, false),
        Field("says", TextLimit(2048, true), true),
    ],
    false,
);

const CODE_LINE: Rule = Object(
    &[
        Field("op", Enum(&["add", "del", "same"]), true),
        Field("n", Positive, true),
        Field("text", TextLimit(2000, false), true),
    ],
    false,
);

const CODE_HUNK: Rule = Object(&[Field("lines", List(&CODE_LINE, 1, 400), true)], false);

const CODE_FILE: Rule = Object(
    &[
        Field("path", TextLimit(512, true), true),
        Field("hunks", List(&CODE_HUNK, 1, 50), true),
    ],
    false,
);

const FIGURE: Rule = Object(
    &[
        Field("label", TextLimit(128, true), true),
        Field("value", TextLimit(64, true), true),
        Field("change", TextLimit(64, false), false),
        Field("good", Boolean, false),
    ],
    false,
);

const ITEM: Rule = Object(
    &[
        Field("id", ID, true),
        Field("title", TextLimit(128, true), true),
        Field("body", TextLimit(4000, false), true),
    ],
    false,
);

const PART: Rule = Discriminated(
    "kind",
    &[
        (
            "preview",
            Object(
                &[
                    Field("id", ID, true),
                    Field("label", TextLimit(64, true), true),
                    Field("title", TextLimit(256, true), true),
                    Field("url", TextLimit(200_000, true), true),
                ],
                false,
            ),
        ),
        (
            "code",
            Object(
                &[
                    Field("id", ID, true),
                    Field("label", TextLimit(64, true), true),
                    Field("title", TextLimit(256, true), true),
                    Field("files", List(&CODE_FILE, 1, 50), true),
                ],
                false,
            ),
        ),
        (
            "image",
            Object(
                &[
                    Field("id", ID, true),
                    Field("label", TextLimit(64, true), true),
                    Field("title", TextLimit(256, true), true),
                    Field("url", TextLimit(2_000_000, true), true),
                    Field("alt", TextLimit(512, false), false),
                ],
                false,
            ),
        ),
        (
            "numbers",
            Object(
                &[
                    Field("id", ID, true),
                    Field("label", TextLimit(64, true), true),
                    Field("title", TextLimit(256, true), true),
                    Field("figures", List(&FIGURE, 1, 24), true),
                ],
                false,
            ),
        ),
        (
            "text",
            Object(
                &[
                    Field("id", ID, true),
                    Field("label", TextLimit(64, true), true),
                    Field("title", TextLimit(256, true), true),
                    Field("subject", TextLimit(512, false), false),
                    Field("to", TextLimit(512, false), false),
                    Field("body", TextLimit(20_000, true), true),
                ],
                false,
            ),
        ),
        (
            "items",
            Object(
                &[
                    Field("id", ID, true),
                    Field("label", TextLimit(64, true), true),
                    Field("title", TextLimit(256, true), true),
                    Field("items", List(&ITEM, 1, 50), true),
                ],
                false,
            ),
        ),
    ],
);

pub const REVIEW: Rule = Object(
    &[
        Field("title", TextLimit(512, true), true),
        Field("reasoning", List(&TextLimit(1024, false), 0, 16), true),
        Field("stage", TextLimit(64, true), false),
        Field("parts", List(&PART, 0, 12), false),
        Field("flags", List(&FLAG, 0, 26), false),
        Field("previousReviewId", Nonempty, false),
        Field("changed", List(&TextLimit(512, true), 0, 16), false),
        Field("producedItemId", String, false),
        Field("reviewer", Nonempty, false),
        Field("taskId", String, false),
    ],
    false,
);
