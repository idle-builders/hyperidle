use super::*;
use crate::input::Rule::ClientKey;

const BY_MESSAGE: Rule = Object(
    &[
        Field("threadId", Nonempty, true),
        Field("messageId", Nonempty, true),
    ],
    true,
);
const BY_KEY: Rule = Object(
    &[
        Field("threadId", Nonempty, true),
        Field("clientKey", ClientKey, true),
    ],
    true,
);

/// Either shape reads a message. Which problems a refusal names follows zod's union.
pub(super) fn parse(input: &Value) -> Result<(), Failure> {
    let (Err(a), Err(b)) = (check(BY_MESSAGE, input), check(BY_KEY, input)) else {
        return Ok(());
    };
    let typed = |issues: &[Value]| issues.iter().all(|v| v["code"] != "invalid_type");
    Err(match (typed(&a), typed(&b)) {
        (true, false) => validation(a),
        (false, true) => validation(b),
        _ => validation(vec![
            json!({"code":"invalid_union","errors":[a,b],"path":[],"message":"Invalid input"}),
        ]),
    })
}
