use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn item_id(prefix: &str, kind: &str, name: &str, local: &str, team: &str) -> String {
    let digest = format!(
        "{:x}",
        Sha256::digest(format!("{kind}\0{name}\0{local}\0team\0{team}"))
    );
    format!("{prefix}{}", &digest[..24])
}

pub fn agent(name: &str, local: &str, team: &str) -> String {
    item_id("pa_", "plugin-agent", name, local, team)
}

pub fn workflow(name: &str, local: &str, team: &str) -> String {
    // Keep the original "routine" hash input so reinstalling preserves IDs.
    item_id("pr_", "plugin-routine", name, local, team)
}

pub fn skill(name: &str, local: &str, team: &str) -> String {
    item_id("ki_", "plugin-skill", name, local, team)
}

fn entries(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub fn documents(manifest: &Value, team: &str) -> Vec<Value> {
    let Some(name) = manifest["name"].as_str() else {
        return Vec::new();
    };
    let mut specs = Vec::new();
    for entry in entries(&manifest["skills"]) {
        if let (Some(dir), Some(body)) = (entry["dirName"].as_str(), entry["body"].as_str()) {
            specs.push(json!({
                "id": skill(name, dir, team),
                "title": dir,
                "body": body,
                "slot": "skill",
                "parentKind": null,
                "parentId": null,
                "scopeKind": "team",
                "scopeId": team,
                "discipline": entry["discipline"],
            }));
        }
    }

    for entry in entries(&manifest["agents"]) {
        if let (Some(local), Some(title), Some(body)) = (
            entry["id"].as_str(),
            entry["name"].as_str(),
            entry["identity"].as_str().filter(|body| !body.is_empty()),
        ) {
            let parent = agent(name, local, team);
            specs.push(json!({
                "id": format!("ki_af_{parent}"),
                "title": format!("{title} — identity"),
                "body": body,
                "slot": "agent_file",
                "parentKind": "agent",
                "parentId": parent,
                "scopeKind": "user",
                "scopeId": parent,
            }));
        }
    }

    for entry in entries(&manifest["workflows"]) {
        if let (Some(local), Some(body)) = (
            entry["id"].as_str(),
            entry["prompt"].as_str().filter(|body| !body.is_empty()),
        ) {
            let parent = workflow(name, local, team);
            let title = entry["name"]
                .as_str()
                .filter(|title| !title.is_empty())
                .unwrap_or("Workflow");
            specs.push(json!({
                "id": format!("ki_rp_{parent}"),
                "title": title,
                "body": body,
                "slot": "prompt",
                "parentKind": "workflow",
                "parentId": parent,
                "scopeKind": "team",
                "scopeId": team,
            }));
        }
    }
    specs
}

pub fn source(manifest: &Value, team: &str, id: &str) -> Option<String> {
    let name = manifest["name"].as_str()?;
    let body = if let Some(parent) = id.strip_prefix("ki_af_") {
        entries(&manifest["agents"]).iter().find_map(|entry| {
            let local = entry["id"].as_str()?;
            let identity = entry["identity"].as_str()?;
            (agent(name, local, team) == parent).then_some(identity)
        })
    } else if let Some(parent) = id.strip_prefix("ki_rp_") {
        entries(&manifest["workflows"])
            .iter()
            .find(|entry| {
                entry["id"]
                    .as_str()
                    .is_some_and(|local| workflow(name, local, team) == parent)
            })
            .and_then(|entry| entry["prompt"].as_str())
    } else {
        entries(&manifest["skills"])
            .iter()
            .find(|entry| {
                entry["dirName"]
                    .as_str()
                    .is_some_and(|dir| skill(name, dir, team) == id)
            })
            .and_then(|entry| entry["body"].as_str())
    };
    body.map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preserves_historical_team_ids() {
        assert_eq!(
            skill("plugin-x", "my-dir", "team-123"),
            "ki_0c66ff1819423ebc1b5aefd9"
        );
        assert_eq!(
            agent("plugin-x", "dev", "team-123"),
            "pa_e08b1a5631d443afcf449c2a"
        );
        assert_eq!(
            workflow("plugin-x", "run", "team-123"),
            "pr_75e9c00d19f5bfc931875994"
        );
    }

    #[test]
    fn only_projects_nonempty_optional_bodies_but_reads_empty_sources() {
        let manifest = json!({
            "name": "plugin-x",
            "skills": [{"dirName": "my-dir", "body": "", "discipline": null}],
            "agents": [{"id": "empty", "name": "Empty", "identity": ""}],
            "workflows": [
                {"id": "run", "name": "", "prompt": "Prompt"},
                {"id": "empty", "name": "Empty", "prompt": ""},
                {"id": "none", "name": "None", "prompt": null}
            ]
        });
        let team = "team-123";
        let specs = documents(&manifest, team);
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0]["body"], "");
        assert_eq!(specs[1]["title"], "Workflow");
        assert_eq!(
            source(&manifest, team, "ki_af_pa_64bac62fa9c86c5b6093ff93").as_deref(),
            Some("")
        );
        assert_eq!(
            source(&manifest, team, "ki_rp_pr_fb704fe644389670a9c019b9").as_deref(),
            Some("")
        );
        assert_eq!(
            source(
                &manifest,
                team,
                &format!("ki_rp_{}", workflow("plugin-x", "none", team))
            ),
            None
        );
        assert_eq!(
            source(&manifest, "another-team", specs[1]["id"].as_str().unwrap()),
            None
        );
    }
}
