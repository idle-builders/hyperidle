use crate::{
    app::Session,
    local::json,
    navigation::{self, Request},
    reader::{object, post, string},
};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::time::Duration;

const UNCERTAIN: &str = "Save uncertain. Reopen person before trying again.";

pub struct Change {
    pub user: String,
    pub team: String,
    pub add: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Confirmed,
    Refused(&'static str),
    Unknown(&'static str),
}

fn memberships(user: &Value, team: &str, add: bool) -> navigation::Result<Vec<String>> {
    let agent = match string(user, "kind") {
        Some("human") => false,
        Some("ai") => true,
        _ => return Err("Person unavailable"),
    };
    if string(user, "role") == Some("system")
        || string(user, "status") == Some("retired")
        || user.get("run").and_then(Value::as_bool) == Some(true)
    {
        return Err("Person unavailable");
    }
    let rows = user
        .get("teams")
        .and_then(Value::as_array)
        .ok_or("Memberships unavailable")?;
    let mut names = Vec::new();
    let mut found = false;
    let mut found_global = false;
    for row in rows {
        let name = string(row, "name")
            .filter(|s| !s.trim().is_empty())
            .ok_or("Memberships unavailable")?;
        if name == team {
            found = true;
            if row.get("isGlobal").and_then(Value::as_bool) == Some(true) {
                found_global = true;
            }
            continue;
        }
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    if agent {
        return if add {
            Ok(vec![team.to_owned()])
        } else {
            Err("An agent must stay in one team.")
        };
    }
    if add {
        names.push(team.to_owned());
        return Ok(names);
    }
    if found_global {
        return Err("Workspace team cannot be removed.");
    }
    if !found {
        return Err("Not a member of that team.");
    }
    if names.is_empty() {
        return Err("Every person must stay in at least one team.");
    }
    Ok(names)
}

enum EditReply {
    Ok,
    Refused(Option<String>),
    Unknown,
}

fn post_edit(client: &Client, session: &Session, body: Value) -> EditReply {
    let request = HttpRequest::post(format!("{}/api/actions/edit_user", session.link.endpoint))
        .header("X-API-Key", &session.link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let Ok(response) = crate::transport::send(client, &request) else {
        return EditReply::Unknown;
    };
    let status = response.status();
    match status {
        400 | 401 | 403 => return EditReply::Refused(None),
        200 | 422 => {}
        _ => return EditReply::Unknown,
    }
    let Ok(bytes) = response.read_to_end_limited(8 * 1024 * 1024) else {
        return EditReply::Unknown;
    };
    let Some(root) = std::str::from_utf8(&bytes).ok().and_then(json) else {
        return EditReply::Unknown;
    };
    match (status, root.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) if root.get("data").is_some_and(|d| d.as_object().is_some()) => {
            EditReply::Ok
        }
        (422, Some(false)) => {
            let Some(problems) = root.get("problems").and_then(Value::as_array) else {
                return EditReply::Unknown;
            };
            if problems.is_empty() || !problems.iter().all(|p| string(p, "code").is_some()) {
                return EditReply::Unknown;
            }
            EditReply::Refused(
                problems
                    .first()
                    .and_then(|p| string(p, "code"))
                    .map(str::to_owned),
            )
        }
        _ => EditReply::Unknown,
    }
}

impl Request for Change {
    type Output = Outcome;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Outcome> {
        let team = self.team.trim();
        if team.is_empty() {
            return Ok(Outcome::Refused("Enter a team name"));
        }
        let load = || -> navigation::Result<Value> {
            let data = post(
                client,
                &session.link,
                "/api/actions/open_user",
                object([("id", self.user.clone().into())]),
            )
            .map_err(|_| "Memberships unavailable")?;
            let user = data
                .get("user")
                .filter(|u| string(u, "id") == Some(self.user.as_str()))
                .ok_or("Person unavailable")?;
            Ok(user.clone())
        };
        let user = match load() {
            Ok(user) => user,
            Err(msg) => return Ok(Outcome::Refused(msg)),
        };
        let agent = string(&user, "kind") == Some("ai");
        let names = match memberships(&user, team, self.add) {
            Ok(names) => names,
            Err(msg) => return Ok(Outcome::Refused(msg)),
        };
        match post_edit(
            client,
            session,
            object([
                ("id", self.user.clone().into()),
                (
                    "teams",
                    Value::Array(names.into_iter().map(Value::from).collect()),
                ),
            ]),
        ) {
            EditReply::Ok => {}
            EditReply::Refused(code) => {
                return Ok(Outcome::Refused(match code.as_deref() {
                    Some("agent_team_not_owners") => {
                        "An owned agent can only join its owner's team."
                    }
                    Some("agent_one_team") => "An agent can only belong to one team.",
                    Some("belonging_required") => "Every user must stay in at least one team.",
                    Some("not_found" | "system_actor") => "Person unavailable.",
                    _ => "Team change rejected. Check membership and try again.",
                }));
            }
            EditReply::Unknown => return Ok(Outcome::Unknown(UNCERTAIN)),
        }
        let Ok(confirmed) = load() else {
            return Ok(Outcome::Unknown(UNCERTAIN));
        };
        let Some(rows) = confirmed.get("teams").and_then(Value::as_array) else {
            return Ok(Outcome::Unknown("Confirmation unavailable"));
        };
        let present = rows.iter().any(|t| string(t, "name") == Some(team));
        let valid = present == self.add && (!agent || rows.len() == 1);
        if !valid {
            return Ok(Outcome::Unknown("Membership not confirmed. Reopen person."));
        }
        Ok(Outcome::Confirmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_other_teams_and_removes_only_selected_team() {
        let user = object([
            ("kind", "human".into()),
            (
                "teams",
                Value::Array(vec![
                    object([("name", "Other".into())]),
                    object([("name", "Chosen".into())]),
                ]),
            ),
        ]);
        assert_eq!(memberships(&user, "Chosen", false).unwrap(), vec!["Other"]);
        assert_eq!(
            memberships(&user, "New", true).unwrap(),
            vec!["Other", "Chosen", "New"]
        );
    }
}
