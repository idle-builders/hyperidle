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

#[cfg(test)]
mod identity_tests {
    use super::*;
    #[test]
    fn identity_slot_uses_exact_returned_id() {
        let data = crate::local::json(
            r#"{"documentIds":[{"id":"skill","slot":"skill"},{"id":" exact ","slot":"agent_file"}]}"#,
        )
        .unwrap();
        assert_eq!(identity_slot(&data), Some("exact".into()));
        let blank =
            crate::local::json(r#"{"documentIds":[{"id":"  ","slot":"agent_file"}]}"#).unwrap();
        assert_eq!(identity_slot(&blank), None);
    }

    #[test]
    fn can_start_identity_enforces_self_and_owned_or_team_agents() {
        let check =
            |raw: &str, viewer: &str| can_start_identity(&crate::local::json(raw).unwrap(), viewer);
        assert!(check(
            r#"{"id":"ada","kind":"human","role":"founder","status":"active"}"#,
            "ada"
        ));
        assert!(!check(
            r#"{"id":"bob","kind":"human","role":"member","status":"active"}"#,
            "ada"
        ));
        assert!(check(
            r#"{"id":"mira","kind":"ai","role":"agent","status":"active","ownerUserId":null}"#,
            "ada"
        ));
        assert!(check(
            r#"{"id":"mira","kind":"ai","role":"agent","status":"active"}"#,
            "ada"
        ));
        assert!(check(
            r#"{"id":"mira","kind":"ai","role":"agent","status":"active","ownerUserId":"ada"}"#,
            "ada"
        ));
        assert!(!check(
            r#"{"id":"mira","kind":"ai","role":"agent","status":"active","ownerUserId":"bob"}"#,
            "ada"
        ));
        assert!(!check(
            r#"{"id":"mira","kind":"ai","role":"agent","status":"active","ownerUserId":123}"#,
            "ada"
        ));
        assert!(!check(
            r#"{"id":"sys","kind":"ai","role":"system","status":"active"}"#,
            "ada"
        ));
        assert!(!check(
            r#"{"id":"old","kind":"ai","role":"agent","status":"retired"}"#,
            "ada"
        ));
        assert!(!check(
            r#"{"id":"r1","kind":"ai","role":"agent","status":"active","run":true}"#,
            "ada"
        ));
        assert!(!check(
            r#"{"id":"ada","kind":"human","role":"founder","status":"active"}"#,
            " "
        ));
    }
}

pub fn identity_slot(data: &Value) -> Option<String> {
    data.get("documentIds")?.as_array()?.iter().find_map(|row| {
        (string(row, "slot") == Some("agent_file"))
            .then(|| {
                string(row, "id")
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
            .flatten()
    })
}

pub fn can_start_identity(user: &Value, viewer: &str) -> bool {
    if viewer.trim().is_empty()
        || string(user, "role") == Some("system")
        || string(user, "status") == Some("retired")
        || user.get("run").and_then(Value::as_bool) == Some(true)
    {
        return false;
    }
    match string(user, "kind") {
        Some("ai") => match user.get("ownerUserId") {
            None | Some(Value::Null) => true,
            Some(Value::String(owner)) => owner == viewer,
            Some(_) => false,
        },
        Some("human") => string(user, "id") == Some(viewer),
        _ => false,
    }
}

pub struct Identity {
    pub id: String,
    pub alive: std::sync::Weak<()>,
}

impl crate::navigation::Request for Identity {
    type Output = (String, String);

    fn run(
        self,
        client: &rune_http::Client,
        session: &crate::app::Session,
    ) -> crate::navigation::Result<Self::Output> {
        self.run_verified(client, session, &|| true)
    }

    fn run_verified(
        self,
        client: &rune_http::Client,
        session: &crate::app::Session,
        verified: &dyn Fn() -> bool,
    ) -> crate::navigation::Result<Self::Output> {
        use crate::reader::{Failure, object, post};
        let target = self.id.trim();
        if target.is_empty() {
            return Err("Person unavailable");
        }
        let data = post(
            client,
            &session.link,
            "/api/actions/open_user",
            object([("id", target.into())]),
        )
        .map_err(|failure| match failure {
            Failure::Denied => "Person unavailable",
            _ => "Profile unavailable. Reopen person.",
        })?;
        let user = data.get("user").ok_or("Person unavailable")?;
        if string(user, "id") != Some(target) || !can_start_identity(user, &session.user) {
            return Err("Person unavailable");
        }
        if let Some(id) = identity_slot(&data) {
            return Ok((target.to_owned(), id));
        }
        if self.alive.strong_count() == 0 {
            return Err("Profile changed. Reopen person.");
        }
        if !verified() {
            return Err("Workspace changed. Try again.");
        }
        let made = post(
            client,
            &session.link,
            "/api/actions/edit_user",
            object([("id", target.into()), ("identity", "".into())]),
        )
        .map_err(|failure| match failure {
            Failure::Denied => "Person unavailable",
            _ => "Save uncertain. Reopen person before trying again.",
        })?;
        let made_user = made
            .get("user")
            .ok_or("Save uncertain. Reopen person before trying again.")?;
        if string(made_user, "id") != Some(target) {
            return Err("Save uncertain. Reopen person before trying again.");
        }
        identity_slot(&made)
            .map(|id| (target.to_owned(), id))
            .ok_or("Its document was not made. Reopen person.")
    }
}
