use crate::{
    input::{Field, Rule, Rule::*, parse_fields},
    review_fields::{ANCHOR, REVIEW},
};
use serde_json::Value;

const ENTITY: Rule = Object(&[Field("id", String, true)], false);
const REFERENCE: Rule = Discriminated(
    "kind",
    &[
        ("document", ENTITY),
        ("task", ENTITY),
        ("message", ENTITY),
        (
            "mention",
            Object(
                &[
                    Field("identityId", Nonempty, true),
                    Field("displayName", Nonempty, true),
                    Field("sourceText", Nonempty, true),
                ],
                false,
            ),
        ),
    ],
);
const INPUT: Rule = Object(
    &[
        Field("threadId", Nonempty, false),
        Field("recipients", Array(&Nonempty, true), false),
        Field("messageId", Nonempty, false),
        Field("clientKey", ClientKey, false),
        Field("text", TextLimit(262144, false), false),
        Field("format", Enum(&["markdown", "html"]), false),
        Field("refs", Array(&REFERENCE, false), false),
        Field("anchor", ANCHOR, false),
        Field(
            "change",
            Object(
                &[
                    Field("from", TextLimit(16384, false), true),
                    Field("to", TextLimit(16384, false), true),
                ],
                false,
            ),
            false,
        ),
        Field("review", REVIEW, false),
        Field(
            "questionnaire",
            Object(
                &[
                    Field("title", TextLimit(512, true), true),
                    Field("question", TextLimit(2048, false), true),
                    Field("options", List(&String, 0, 16), true),
                ],
                false,
            ),
            false,
        ),
        Field(
            "verdict",
            Object(
                &[
                    Field("decision", Enum(&["approve", "reject"]), true),
                    Field("resolvesMessageId", String, true),
                    Field("note", TextLimit(2048, false), false),
                ],
                false,
            ),
            false,
        ),
        Field(
            "answer",
            Object(
                &[
                    Field("resolvesMessageId", String, true),
                    Field("option", String, false),
                    Field("text", TextLimit(2048, false), false),
                ],
                false,
            ),
            false,
        ),
        Field("huddle", Object(&[], true), false),
    ],
    true,
);

pub fn parse(input: Value) -> Result<Value, Vec<Value>> {
    parse_fields(INPUT, input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_send_fields_survive() {
        let mut input =
            json!({"threadId":"thread-1","review":{"title":"Review","reasoning":["looks good"]}});
        assert_eq!(parse(input.clone()).unwrap(), input);
        input["review"]["taskId"] = json!("task-xyz");
        assert_eq!(parse(input.clone()).unwrap(), input);
        let mut message = json!({"text":"@Bob","refs":[{"kind":"mention","identityId":"u-1","displayName":"Bob"}]});
        assert!(parse(message.clone()).is_err());
        message["refs"][0]["sourceText"] = json!("@Bob");
        assert_eq!(parse(message.clone()).unwrap(), message);
        let v=parse(json!({"threadId":"t","refs":[{"kind":"document","id":"a","identityId":"b"}],"change":{"from":"x","to":"y","settled":{"state":"invalid"}},"verdict":{"decision":"approve","resolvesMessageId":"r","extra":"x"}})).unwrap();
        assert_eq!(v["refs"][0], json!({"kind":"document","id":"a"}));
        assert!(v["change"].get("settled").is_none());
        assert!(v["verdict"].get("extra").is_none());
        let errors=parse(json!({"clientKey":"?","review":{"title":"x","reasoning":[],"parts":[{"kind":"unknown"}]}})).unwrap_err();
        assert_eq!(errors[0]["minimum"], 8);
        assert_eq!(errors[1]["code"], "invalid_format");
        assert_eq!(errors[2]["path"], json!(["review", "parts", 0, "kind"]));
    }

    #[test]
    fn projects_all_review_parts_spots_and_strips_nested_extras() {
        let input: Value = serde_json::from_str(
            r#"{
                "anchor": {
                    "id": "a1", "part": "p1", "label": "lbl", "review": "r1", "extra": 1,
                    "spot": {"kind": "range", "start": 0.0, "end": 5.0, "extra": true}
                },
                "review": {
                    "title": "Review", "reasoning": ["ok"], "stage": "Design",
                    "previousReviewId": "r0", "changed": ["fix"],
                    "producedItemId": "", "reviewer": "u1", "taskId": "", "redacted": true,
                    "parts": [
                        {"kind": "preview", "id": "p1", "label": "L", "title": "T", "url": "https://a", "extra": 1},
                        {"kind": "code", "id": "p2", "label": "L", "title": "T", "extra": 1, "files": [
                            {"path": "a.rs", "extra": 2, "hunks": [
                                {"extra": 3, "lines": [{"op": "add", "n": 1.0, "text": "", "extra": 4}]}
                            ]}
                        ]},
                        {"kind": "image", "id": "p3", "label": "L", "title": "T", "url": "https://i", "alt": "", "extra": 1},
                        {"kind": "numbers", "id": "p4", "label": "L", "title": "T", "extra": 1, "figures": [
                            {"label": "M", "value": "1", "change": "", "good": false, "extra": 2}
                        ]},
                        {"kind": "text", "id": "p5", "label": "L", "title": "T", "subject": "", "to": "", "body": "hi", "extra": 1},
                        {"kind": "items", "id": "p6", "label": "L", "title": "T", "extra": 1, "items": [
                            {"id": "i1", "title": "it", "body": "", "extra": 2}
                        ]}
                    ],
                    "flags": [
                        {"id": "f1", "part": "p1", "label": "L", "says": "check", "extra": 1, "spot": {"kind": "element", "selector": "h1", "extra": 2}},
                        {"id": "f2", "part": "p2", "label": "L", "says": "check", "spot": {"kind": "line", "file": "a.rs", "line": 1.0, "removed": false, "extra": 2}},
                        {"id": "f3", "part": "p3", "label": "L", "says": "check", "spot": {"kind": "region", "x": -0.0, "y": 0.0, "w": 1.0, "h": 0.5, "extra": 2}},
                        {"id": "f4", "part": "p4", "label": "L", "says": "check", "spot": {"kind": "figure", "label": "M", "extra": 2}},
                        {"id": "f5", "part": "p5", "label": "L", "says": "check", "spot": {"kind": "range", "start": 0.0, "end": 2.0, "extra": 2}},
                        {"id": "f6", "part": "p6", "label": "L", "says": "check", "spot": {"kind": "item", "item": "i1", "extra": 2}}
                    ]
                }
            }"#,
        )
        .unwrap();
        let out = parse(input).unwrap();
        assert_eq!(
            out["anchor"],
            json!({"id": "a1", "part": "p1", "label": "lbl", "review": "r1", "spot": {"kind": "range", "start": 0, "end": 5}})
        );
        assert!(out["review"].get("redacted").is_none());
        assert_eq!(
            out["review"]["parts"][1],
            json!({"kind": "code", "id": "p2", "label": "L", "title": "T", "files": [{"path": "a.rs", "hunks": [{"lines": [{"op": "add", "n": 1, "text": ""}]}]}]})
        );
        assert_eq!(
            out["review"]["flags"][1]["spot"],
            json!({"kind": "line", "file": "a.rs", "line": 1, "removed": false})
        );
        assert_eq!(
            out["review"]["flags"][2]["spot"],
            json!({"kind": "region", "x": 0, "y": 0, "w": 1, "h": 0.5})
        );
    }

    #[test]
    fn rejects_unknown_server_fields_and_malformed_nested_shapes_like_zod() {
        // Strict root rejects server/read-side fields; strict huddle rejects server payload fields.
        let root_err = parse(json!({
            "id": "m1", "senderId": "u1", "extra": "x", "toolCalls": [],
            "huddle": {"startedAt": "2025", "endedAt": null, "people": []}
        }))
        .unwrap_err();
        assert_eq!(root_err[0]["code"], "unrecognized_keys");
        assert_eq!(root_err[0]["path"], json!(["huddle"]));
        assert_eq!(root_err[1]["code"], "unrecognized_keys");
        assert_eq!(root_err[1]["path"], json!([]));
        assert_eq!(parse(json!({"huddle": {}})).unwrap(), json!({"huddle": {}}));

        // range.start has no explicit .max(), so exceeding MAX_SAFE_INTEGER emits only the int issue.
        let safeint = parse(json!({
            "anchor": {"id": "a", "part": "p", "label": "l", "spot": {"kind": "range", "start": 9_007_199_254_740_992_i64, "end": 1}}
        }))
        .unwrap_err();
        assert_eq!(
            safeint,
            vec![json!({
                "code": "too_big",
                "maximum": 9_007_199_254_740_991_i64,
                "note": "Integers must be within the safe integer range.",
                "origin": "int",
                "inclusive": true,
                "path": ["anchor", "spot", "start"],
                "message": "Too big: expected int to be <=9007199254740991"
            })]
        );

        // Oversized review lists short-circuit before validating malformed elements.
        let over_parts = parse(json!({
            "review": {"title": "t", "reasoning": [], "parts": vec![json!({"kind": "bad"}); 13]}
        }))
        .unwrap_err();
        assert_eq!(
            over_parts,
            vec![json!({
                "origin": "array",
                "code": "too_big",
                "maximum": 12,
                "inclusive": true,
                "path": ["review", "parts"],
                "message": "Too big: expected array to have <=12 items"
            })]
        );
        let over_lines = parse(json!({
            "review": {
                "title": "t", "reasoning": [],
                "parts": [{"kind": "code", "id": "1", "label": "l", "title": "t", "files": [{"path": "p", "hunks": [{"lines": vec![json!({}); 401]}]}]}]
            }
        }))
        .unwrap_err();
        assert_eq!(over_lines.len(), 1);
        assert_eq!(over_lines[0]["code"], "too_big");
        assert_eq!(
            over_lines[0]["path"],
            json!(["review", "parts", 0, "files", 0, "hunks", 0, "lines"])
        );

        // Malformed nested discriminated unions, fractional ints, and Unicode code point bounds.
        let nested = parse(json!({
            "clientKey": "😀😀😀😀😀😀😀",
            "refs": [false, {}],
            "anchor": {"id": "a", "part": "p", "label": "l", "spot": {"kind": "region", "x": -0.1, "y": 1.1, "w": "a", "h": null}}
        }))
        .unwrap_err();
        assert_eq!(nested[0]["path"], json!(["clientKey"]));
        assert_eq!(nested[0]["code"], "too_small");
        assert_eq!(nested[1]["code"], "invalid_format");
        assert_eq!(nested[2]["path"], json!(["refs", 0]));
        assert_eq!(nested[2]["expected"], "object");
        assert_eq!(nested[3]["path"], json!(["refs", 1, "kind"]));
        assert_eq!(nested[3]["code"], "invalid_union");
        assert_eq!(nested[4]["path"], json!(["anchor", "spot", "x"]));
        assert_eq!(nested[5]["path"], json!(["anchor", "spot", "y"]));
        assert_eq!(nested[6]["path"], json!(["anchor", "spot", "w"]));
        assert_eq!(nested[7]["path"], json!(["anchor", "spot", "h"]));
    }
}
