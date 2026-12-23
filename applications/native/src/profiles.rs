use crate::reader::string;
use rune_json::Value;

pub fn documents(data: &Value, agent: bool) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    for row in data
        .get("documentIds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let label = match (agent, string(row, "slot")) {
            (true, Some("agent_file")) => "Identity",
            (false, Some("agent_file")) => "About",
            (true, Some("skill")) => "Skill",
            (true, Some("rule")) => "Rule",
            _ => continue,
        };
        if let Some(id) = string(row, "id").map(str::trim).filter(|id| !id.is_empty())
            && !out.iter().any(|(seen, _)| seen == id)
        {
            out.push((id.into(), label));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supported_documents_have_names_and_unique_links() {
        let raw = r#"{"documentIds":[{"id":" a ","slot":"agent_file"},{"id":"b","slot":"skill"},{"id":"a","slot":"agent_file"},{"id":"c","slot":"rule"},{"id":"m","slot":"memory"},{"id":" ","slot":"skill"},{"id":"x","slot":"unknown"}]}"#;
        let data = crate::local::json(raw).unwrap();
        assert_eq!(
            documents(&data, true),
            vec![
                ("a".into(), "Identity"),
                ("b".into(), "Skill"),
                ("c".into(), "Rule")
            ]
        );
        assert_eq!(documents(&data, false), vec![("a".into(), "About")]);
    }
}
