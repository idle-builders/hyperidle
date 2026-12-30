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
        Field("clientKey", ClientKey(false), false),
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
}
