use serde_json::Value;

const SYSTEM_ACTOR_ID: &str = "system:propagation";

/// Checks event filters and loop guards after the caller checks reach and event eligibility.
#[allow(clippy::too_many_arguments)]
pub fn matches(
    filter: Option<&str>,
    who: &str,
    workflow: &str,
    actor: &str,
    object_id: &str,
    before: Option<&str>,
    after: Option<&str>,
    task_workflow: Option<&str>,
    made_by: Option<&str>,
    started_by: Option<&str>,
    busy: bool,
) -> bool {
    let filter = filter.and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    let step = filter.as_ref().and_then(|filter| filter.get("step"));
    if let Some(filter) = &filter {
        if filter
            .get("objectId")
            .is_some_and(|id| id.as_str() != Some(object_id))
        {
            return false;
        }
        if let Some(state) = filter.get("state") {
            // Read only here: either side can be a whole document.
            let side = |raw: Option<&str>| {
                raw.and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .unwrap_or_default()
            };
            if !same_scalar(side(after).get("state"), state)
                || same_scalar(side(before).get("state"), state)
            {
                return false;
            }
        }
    }

    if let Some(step) = step {
        let step_matches = match made_by {
            Some(id) => step.as_str() == Some(id),
            None => step.is_null(),
        };
        return step_matches && task_workflow == Some(workflow);
    }

    if task_workflow.is_some_and(|id| !id.is_empty()) || started_by == Some(SYSTEM_ACTOR_ID) || busy
    {
        return false;
    }

    let who = serde_json::from_str::<Value>(who).unwrap_or(Value::Null);
    !(who.get("type").and_then(Value::as_str) == Some("agent")
        && who.get("agentId").and_then(Value::as_str) == Some(actor))
}

fn same_scalar(actual: Option<&Value>, expected: &Value) -> bool {
    match expected {
        // JavaScript compares objects by identity and represents numbers as doubles.
        Value::Array(_) | Value::Object(_) => false,
        Value::Number(number) => actual.and_then(Value::as_f64) == number.as_f64(),
        _ => actual == Some(expected),
    }
}

#[cfg(test)]
mod tests {
    use super::matches;
    use serde_json::{Value, json};

    #[test]
    fn event_eligibility() {
        // filter, who, task workflow, making step, starter, busy, before, after, expected
        let cases: Value = serde_json::from_str(r###"[
            [null,"{}",null,null,null,false,null,{},true],
            ["bad","bad",null,null,null,false,null,{},true],
            ["{\"objectId\":\"other\"}","{}",null,null,null,false,null,{},false],
            ["{\"objectId\":\"object\",\"state\":\"done\"}","{}",null,null,null,false,{"state":"open"},{"state":"done"},true],
            ["{\"state\":\"done\"}","{}",null,null,null,false,{"state":"done"},{"state":"done"},false],
            ["{\"state\":\"done\"}","{}",null,null,null,false,{},{"state":"open"},false],
            ["{\"state\":null}","{}",null,null,null,false,{},{"state":null},true],
            ["{\"state\":null}","{}",null,null,null,false,{}, {},false],
            ["{\"step\":\"one\"}","{\"type\":\"agent\",\"agentId\":\"actor\"}","flow","one","system:propagation",true,null,{},true],
            ["{\"step\":\"one\"}","{}","other","one",null,false,null,{},false],
            ["{\"step\":\"one\"}","{}","flow","two",null,false,null,{},false],
            ["{\"step\":null}","{}","flow",null,null,false,null,{},true],
            [null,"{}","other",null,null,false,null,{},false],
            [null,"{}",null,null,"system:propagation",false,null,{},false],
            [null,"{}",null,null,null,true,null,{},false],
            [null,"{\"type\":\"agent\",\"agentId\":\"actor\"}",null,null,null,false,null,{},false],
            [null,"{\"type\":\"agent\",\"agentId\":\"other\"}",null,null,null,false,null,{},true],
            [null,"{\"type\":\"person\",\"userId\":\"actor\"}",null,null,null,false,null,{},true],
            [null,"{}","",null,null,false,null,{},true],
            ["{\"state\":[]}","{}",null,null,null,false,{},{"state":[]},false]
        ]"###).unwrap();

        for (index, case) in cases.as_array().unwrap().iter().enumerate() {
            let result = matches(
                case[0].as_str(),
                case[1].as_str().unwrap(),
                "flow",
                "actor",
                "object",
                Some(&case[6].to_string()),
                Some(&case[7].to_string()),
                case[2].as_str(),
                case[3].as_str(),
                case[4].as_str(),
                case[5].as_bool().unwrap(),
            );
            assert_eq!(json!(result), case[8], "case {}", index + 1);
        }
    }
}
