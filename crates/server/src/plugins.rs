use crate::input::{Field, Rule::*, parse_fields};
use hyperidle_domain::{plugin_manifest, sort};
use hyperidle_pg::{Error, GenericClient};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path};

pub fn parse(v: Value) -> Result<Value, Vec<Value>> {
    parse_fields(
        Object(
            &[
                Field("ids", Array(&String, false), false),
                Field("state", Enum(&["enabled", "disabled", "available"]), false),
                Field("text", Nonempty, false),
            ],
            true,
        ),
        v,
    )
}
pub fn matches(p: &Value, input: &Value) -> bool {
    input["ids"]
        .as_array()
        .is_none_or(|ids| ids.contains(&p["id"]))
        && input.get("state").is_none_or(|state| state == &p["state"])
        && input["text"].as_str().is_none_or(|s| {
            let needle = s.to_lowercase();
            ["name", "id"].iter().any(|k| {
                p[*k]
                    .as_str()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            })
        })
}

/// The installed plugins, or only the one named.
pub async fn installed(
    db: &impl GenericClient,
    actor: &str,
    id: Option<&str>,
) -> Result<Vec<Value>, Error> {
    let query = format!(
        r#"WITH parts AS (
 SELECT c.*,u.name,w.id AS workflow,s.event,s.schedule,s.who,
 d.title,d.slot,d.parent_kind,d.parent_id
 FROM plugin_contributions c
 LEFT JOIN users u ON c.kind='agent' AND u.id=c.entity_id
 LEFT JOIN workflows w ON c.kind='workflow' AND w.id=c.entity_id
 LEFT JOIN workflow_steps s ON s.workflow_id=w.id AND s.id=w.id
 LEFT JOIN documents d ON c.kind='document' AND d.id=c.entity_id AND {}
 )
 SELECT p.id,p.name,p.version,p.description,p.state,p.scope_team_id,p.source_kind,p.source_address,
 p.installed_by,p.installed_at,p.updated_at,p.disabled_at,
 CASE WHEN row_number() OVER (PARTITION BY p.id ORDER BY c.seq)=1 THEN p.mcp_servers END,
 c.kind,c.entity_id,c.detached_at,c.detached_by,c.name,c.workflow,c.event,c.schedule,c.who,c.title,c.slot,c.parent_kind,c.parent_id
 FROM plugins p LEFT JOIN parts c ON c.plugin_id=p.id
 WHERE p.state<>'removed' AND ($2::text IS NULL OR p.id=$2) ORDER BY p.installed_at,p.id,c.seq"#,
        crate::document_rows::VISIBLE
    );
    let mut rows = Vec::<Value>::new();
    for row in db.query(&query, &[&actor, &id]).await? {
        let get = |i: usize| row.try_get::<_, &str>(i);
        let opt = |i: usize| row.try_get::<_, Option<&str>>(i);
        let id = get(0)?;
        if rows.last().is_none_or(|p| p["id"] != id) {
            rows.push(json!({"id":id,"name":get(1)?,"version":get(2)?,"description":opt(3)?,"state":get(4)?,
 "scope":{"kind":"team","teamId":get(5)?},"source":{"kind":get(6)?,"address":get(7)?},
 "installedBy":opt(8)?,"installedAt":get(9)?,"updatedAt":get(10)?,"disabledAt":opt(11)?,
 "mcp":opt(12)?,"contributions":[]}));
        }
        let Some(kind) = opt(13)? else { continue };
        let key = get(14)?;
        let mut label = opt(17)?.or(opt(22)?).unwrap_or(key);
        let mut agent = None;
        if opt(18)?.is_some() {
            label = opt(19)?.or(opt(20)?).unwrap_or("");
            let who: Value = serde_json::from_str(opt(21)?.unwrap_or("")).unwrap_or_default();
            agent = Some(
                if who["type"] == "agent" {
                    who["agentId"].as_str().unwrap_or_default()
                } else {
                    ""
                }
                .to_owned(),
            );
        } else if opt(24)? == Some("agent") {
            agent = opt(25)?.map(str::to_owned)
        }
        let parent = if opt(24)? == Some("workflow") {
            opt(25)?
        } else {
            None
        };
        rows.last_mut().unwrap()["contributions"].as_array_mut().unwrap().push(json!({"kind":kind,"entityId":key,"label":label,"key":key,"manifestKey":key,"slot":opt(23)?,"agentId":agent,"detachedAt":opt(15)?,"detachedBy":opt(16)?,"parent":parent}));
    }
    Ok(rows)
}
pub fn decorate(p: &mut Value) {
    let source = &mut p["source"];
    source["found"] = json!(
        !matches!(source["kind"].as_str(), Some("folder" | "zip"))
            || Path::new(source["address"].as_str().unwrap()).exists()
    );
    let mcp = p.as_object_mut().unwrap().remove("mcp").unwrap();
    let name = p["name"].clone();
    let parts = p["contributions"].as_array_mut().unwrap();
    let workflows: HashMap<_, _> = parts
        .iter()
        .enumerate()
        .filter(|(_, c)| c["kind"] == "workflow" && c["agentId"].is_string())
        .map(|(i, c)| (c["entityId"].as_str().unwrap().to_owned(), i))
        .collect();
    for i in 0..parts.len() {
        let parent = parts[i].as_object_mut().unwrap().remove("parent").unwrap();
        if let Some(w) = parent.as_str().and_then(|id| workflows.get(id)) {
            parts[i]["agentId"] = parts[*w]["agentId"].clone();
            parts[*w]["label"] = parts[i]["label"].clone();
        }
    }

    if let Some(names) = mcp
        .as_str()
        .and_then(|s| serde_json::from_str::<Vec<std::string::String>>(s).ok())
    {
        let servers=names.into_iter().map(|server|{
            let key=format!("{}/{server}",name.as_str().unwrap());
            json!({"kind":"mcp_server","entityId":key,"key":key,"label":server,"manifestKey":server,"slot":null,"agentId":null,"detachedBy":null,"detachedAt":null})
        });
        parts.splice(0..0, servers);
    }
}
#[derive(Clone)]
pub struct BundledPlugins(pub std::path::PathBuf);

fn available(m: &Value, path: &Path) -> Value {
    let mut adds = Vec::new();
    let mut names = HashMap::new();
    let mut add = |kind: &str, label: &Value, slot: Option<&str>, agent: &Value, what: &Value| {
        adds.push(json!({"kind":kind,"label":label,"slot":slot,"agent":agent,"what":what}));
    };
    for a in m["agents"].as_array().unwrap() {
        names.insert(a["id"].as_str().unwrap(), &a["name"]);
        add("agent", &a["name"], None, &Value::Null, &a["what"]);
        if !a["identity"].is_null() {
            add(
                "document",
                &json!(format!("{} — identity", a["name"].as_str().unwrap())),
                Some("agent_file"),
                &a["name"],
                &Value::Null,
            );
        }
    }
    for skill in m["skills"].as_array().unwrap() {
        add(
            "document",
            &skill["dirName"],
            Some("skill"),
            &Value::Null,
            &Value::Null,
        );
    }
    for w in m["workflows"].as_array().unwrap() {
        let agent = names
            .get(w["agentId"].as_str().unwrap_or_default())
            .copied()
            .unwrap_or(&Value::Null);
        add("workflow", &w["name"], None, agent, &Value::Null);
        if w["prompt"].as_str().is_some_and(|s| !s.is_empty()) {
            add("document", &w["name"], Some("prompt"), agent, &Value::Null);
        }
    }
    for server in plugin_manifest::mcp(path) {
        add(
            "mcp_server",
            &server["name"],
            None,
            &Value::Null,
            &Value::Null,
        )
    }
    json!({"id":m["name"],"name":m["name"],"version":m["version"],"description":m["description"],"state":"available","adds":adds})
}

pub fn list(
    mut rows: Vec<Value>,
    input: &Value,
    teams: &[std::string::String],
    bundles: Option<BundledPlugins>,
) -> Vec<Value> {
    let mut options = vec![];
    // Only a bundle that is not installed can be asked for as "available".
    if input.get("state").is_none_or(|state| state == "available")
        && !teams.is_empty()
        && let Some(root) = bundles
        && let Ok(entries) = std::fs::read_dir(root.0)
    {
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|f| f.is_dir()) {
                continue;
            }
            let Ok(m) = plugin_manifest::parse(&entry.path()) else {
                continue;
            };
            if teams.iter().all(|team| {
                rows.iter()
                    .any(|p| p["name"] == m["name"] && p["scope"]["teamId"] == *team)
            }) {
                continue;
            }
            let candidate = available(&m, &entry.path());
            if matches(&candidate, input) {
                options.push(candidate)
            }
        }
        options
            .sort_by(|a, b| sort::names(a["name"].as_str().unwrap(), b["name"].as_str().unwrap()));
    }
    rows.retain(|p| matches(p, input));
    for row in &mut rows {
        decorate(row)
    }
    rows.extend(options);
    rows
}
