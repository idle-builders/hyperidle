//! Read Agent Plugins 1.0.0 contributions from a plugin directory.

use serde_json::{Value, json};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

const SCHEMA: &str = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";
const FIELDS: &[&str] = &[
    "$schema",
    "name",
    "version",
    "description",
    "author",
    "homepage",
    "repository",
    "license",
    "keywords",
    "extensions",
];
const EVENTS: &[&str] = &[
    "task.created",
    "task.changed",
    "thread.created",
    "thread.message",
    "thread.changed",
    "document.created",
    "document.changed",
    "user.created",
    "user.changed",
];

/// Parse plugin.json and discover its skills.
pub fn parse(root: &Path) -> Result<Value, String> {
    let text = read_contained(root, &root.join("plugin.json"))
        .ok_or("Cannot read plugin.json: file is missing or outside the plugin")?;
    let raw = OrderedJson::parse(&text).map_err(|err| format!("Cannot read plugin.json: {err}"))?;
    let obj = raw.object().ok_or("plugin.json must be a JSON object")?;
    let schema = raw
        .get("$schema")
        .ok_or("plugin.json is missing required field \"$schema\"")?;
    if schema.string() != Some(SCHEMA) {
        return Err(format!(
            "plugin.json \"$schema\" must be \"{SCHEMA}\" (got: {})",
            schema.compact()
        ));
    }
    let name = raw
        .get("name")
        .ok_or("plugin.json is missing required field \"name\"")?;
    let name = name.string().filter(|name| valid_name(name)).ok_or_else(|| {
        format!("plugin.json \"name\" is invalid: must be 1–64 lowercase alphanumeric characters, hyphens or periods; no leading/trailing or consecutive separators (got: {})", name.compact())
    })?;

    let mut warnings = Vec::new();
    for (field, _) in obj {
        if !FIELDS.contains(&field.as_str()) {
            warnings.push(json!({
                "code": "UNKNOWN_TOP_LEVEL_FIELD",
                "message": format!("Unknown top-level field \"{field}\" — ignored per the plugin spec"),
            }));
        }
    }
    let mut agents = Vec::new();
    let mut workflows = Vec::new();
    if let Some(extensions) = raw.get("extensions") {
        if extensions.object().is_none() {
            warnings.push(json!({
                "code": "NON_OBJECT_EXTENSIONS",
                "message": "plugin.json \"extensions\" is not an object — ignored",
            }));
        } else if let Some(extension) = extensions.get("io.hyperidle") {
            agents = contributions(extension, "agents", &mut warnings, |item, warnings| {
                agent(root, item, warnings)
            });
            workflows = contributions(extension, "workflows", &mut warnings, |item, _| {
                workflow(item)
            });
        }
    }
    let version = match raw.get("version") {
        None => "0",
        Some(version) => version.string().ok_or_else(|| {
            format!(
                "plugin.json \"version\" must be a string (got: {})",
                version.compact()
            )
        })?,
    };
    Ok(json!({
        "name": name, "version": version, "description": raw.text("description"),
        "warnings": warnings, "skills": skills(root), "agents": agents, "workflows": workflows,
    }))
}

/// Read MCP server declarations as data, preserving their declaration order.
pub fn mcp(root: &Path) -> Vec<Value> {
    let Some(raw) = read_contained(root, &root.join("mcp.json"))
        .and_then(|text| OrderedJson::parse(&text).ok())
    else {
        return Vec::new();
    };
    raw.object()
        .unwrap_or_default()
        .iter()
        .filter(|(_, config)| config.object().is_some())
        .map(|(name, config)| json!({"name": name, "config": config.value()}))
        .collect()
}

/// The names of `mcp`, as an install stores them.
pub fn mcp_names(root: &Path) -> String {
    let names: Vec<_> = mcp(root)
        .into_iter()
        .map(|mut server| server["name"].take())
        .collect();
    Value::from(names).to_string()
}

fn valid_name(name: &str) -> bool {
    let alphanumeric = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let separator = |byte: &u8| matches!(byte, b'-' | b'.');
    let bytes = name.as_bytes();
    bytes.len() <= 64
        && bytes.first().is_some_and(alphanumeric)
        && bytes.last().is_some_and(alphanumeric)
        && bytes
            .iter()
            .all(|byte| alphanumeric(byte) || separator(byte))
        && !bytes.windows(2).any(|pair| pair.iter().all(separator))
}

fn read_contained(root: &Path, file: &Path) -> Option<String> {
    let real_root = root.canonicalize().ok()?;
    let real_file = file.canonicalize().ok()?;
    // A named pipe would wait for a writer during workspace migration.
    if !real_file.starts_with(real_root) || !real_file.is_file() {
        return None;
    }
    Some(String::from_utf8_lossy(&fs::read(real_file).ok()?).into_owned())
}

/// The path made absolute, its `.` and `..` removed before any link is followed.
pub fn resolve(path: &Path) -> PathBuf {
    let absolute = std::env::current_dir().unwrap_or_default().join(path);
    let mut resolved = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            _ => resolved.push(component),
        }
    }
    resolved
}

fn skills(root: &Path) -> Vec<Value> {
    let Ok(entries) = fs::read_dir(root.join("skills")) else {
        return Vec::new();
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    entries
        .into_iter()
        .filter_map(|entry| {
            if !entry.path().is_dir() {
                return None;
            }
            let body = read_contained(root, &entry.path().join("SKILL.md"))?;
            Some(json!({
                "dirName": entry.file_name().to_string_lossy(),
                "discipline": discipline(&body),
                "body": body,
            }))
        })
        .collect()
}

fn discipline(body: &str) -> Option<&str> {
    let (opening, remainder) = body.split_once('\n')?;
    let delimiter = |line: &str| line.trim_end_matches('\r').trim_end_matches([' ', '\t']) == "---";
    if !delimiter(opening) {
        return None;
    }
    let mut candidate = None;
    remainder.lines().find(|line| {
        if delimiter(line) {
            return true;
        }
        if candidate.is_none() {
            candidate = line
                .strip_prefix("discipline:")
                .filter(|value| value.starts_with([' ', '\t']))
                .map(str::trim);
        }
        false
    })?;
    let line = candidate?;
    if line.starts_with('#') {
        return None;
    }
    let mut value = None;
    if let Some(quote @ ('\'' | '"')) = line.chars().next() {
        value = line[1..].match_indices(quote).find_map(|(index, _)| {
            let tail = &line[index + 2..];
            (tail.is_empty()
                || (tail.starts_with([' ', '\t'])
                    && tail.trim_start_matches([' ', '\t']).starts_with('#')))
            .then_some(&line[1..index + 1])
        });
    }
    let value = value
        .unwrap_or_else(|| {
            line.as_bytes()
                .windows(2)
                .position(|pair| matches!(pair, [b' ' | b'\t', b'#']))
                .map_or(line, |index| &line[..index])
        })
        .trim();
    (!value.is_empty()).then_some(value)
}

fn invalid(warnings: &mut Vec<Value>, message: String) {
    warnings.push(json!({"code": "INVALID_CONTRIBUTION", "message": message}));
}

fn contributions(
    extension: &OrderedJson,
    field: &str,
    warnings: &mut Vec<Value>,
    mut parse_item: impl FnMut(&OrderedJson, &mut Vec<Value>) -> Result<Value, String>,
) -> Vec<Value> {
    let Some(OrderedJson::Array(items)) = extension.get(field) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| match parse_item(item, warnings) {
            Ok(value) => Some(value),
            Err(message) => {
                invalid(warnings, message);
                None
            }
        })
        .collect()
}

fn required<'a>(
    item: &'a OrderedJson,
    label: &str,
    fields: &[&str],
) -> Result<Vec<&'a str>, String> {
    if item.object().is_none() {
        return Err(format!("{label} entry is not an object — skipped"));
    }
    let id = item
        .text("id")
        .filter(|id| !id.is_empty())
        .ok_or_else(|| format!("{label} missing required string \"id\" — skipped"))?;
    fields
        .iter()
        .map(|field| {
            item.text(field)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    format!("{label} \"{id}\" missing required string \"{field}\" — skipped")
                })
        })
        .collect()
}

fn agent(root: &Path, item: &OrderedJson, warnings: &mut Vec<Value>) -> Result<Value, String> {
    let fields = required(
        item,
        "Agent",
        &["id", "name", "discipline", "agentCategory"],
    )?;
    let id = fields[0];
    let mut identity = None;
    if let Some(file) = item.text("identity").filter(|file| !file.is_empty()) {
        identity = read_contained(root, &resolve(&root.join(file)));
        if identity.is_none() {
            invalid(
                warnings,
                format!(
                    "Agent \"{id}\" identity file \"{file}\" is missing or outside the plugin — agent installed without one"
                ),
            );
        }
    }
    Ok(json!({
        "id": id, "name": fields[1], "discipline": fields[2], "agentCategory": fields[3],
        "what": item.text("what").filter(|what| !what.is_empty()), "identity": identity,
    }))
}

fn workflow(item: &OrderedJson) -> Result<Value, String> {
    let fields = required(item, "Workflow", &["id", "name", "agentId"])?;
    let id = fields[0];
    let event = item.text("event");
    let schedule = item.text("schedule");
    if event.is_some() == schedule.is_some() {
        return Err(format!(
            "Workflow \"{id}\" must set exactly one of \"event\"/\"schedule\" — skipped"
        ));
    }
    let mut filter = None;
    if let Some(event) = event {
        if !EVENTS.contains(&event) {
            return Err(format!(
                "Workflow \"{id}\" has invalid \"event\" {} — skipped (valid: {})",
                json!(event),
                EVENTS.join(", ")
            ));
        }
        filter = item
            .get("filter")
            .filter(|value| value.object().is_some())
            .map(OrderedJson::compact);
    }
    Ok(json!({
        "id": id, "name": fields[1], "agentId": fields[2], "event": event,
        "schedule": schedule, "prompt": item.text("prompt"), "filter": filter,
    }))
}

// Value's default map sorts keys. JS enumeration order matters for warnings,
// MCP entries and the serialized workflow filter, including nested objects.
enum OrderedJson {
    Object(Vec<(String, Self)>),
    Array(Vec<Self>),
    Scalar(Value),
}

impl OrderedJson {
    fn parse(text: &str) -> Result<Self, serde_json::Error> {
        // Validate structure and depth before walking the tokens for key order.
        serde_json::from_str::<Value>(text)?;
        Ok(Self::read(&mut text.trim_ascii_start()))
    }

    fn read(input: &mut &str) -> Self {
        match input.as_bytes()[0] {
            b'{' => {
                advance(input, 1);
                let mut entries: Vec<(String, Self)> = Vec::new();
                while !input.starts_with('}') {
                    let key = match token(input) {
                        Value::String(key) => key,
                        _ => unreachable!("validated JSON object key"),
                    };
                    advance(input, 1); // colon
                    let value = Self::read(input);
                    if let Some((_, existing)) = entries.iter_mut().find(|(name, _)| *name == key) {
                        *existing = value;
                    } else {
                        entries.push((key, value));
                    }
                    if input.starts_with(',') {
                        advance(input, 1);
                    }
                }
                advance(input, 1);
                // JS enumerates array-index keys first in ascending order.
                entries.sort_by_key(|(key, _)| {
                    key.parse::<u32>()
                        .ok()
                        .filter(|index| index.to_string() == *key)
                        .unwrap_or(u32::MAX)
                });
                Self::Object(entries)
            }
            b'[' => {
                advance(input, 1);
                let mut items = Vec::new();
                while !input.starts_with(']') {
                    items.push(Self::read(input));
                    if input.starts_with(',') {
                        advance(input, 1);
                    }
                }
                advance(input, 1);
                Self::Array(items)
            }
            _ => Self::Scalar(token(input)),
        }
    }

    fn object(&self) -> Option<&[(String, Self)]> {
        match self {
            Self::Object(entries) => Some(entries),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&Self> {
        self.object()?
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    fn text(&self, key: &str) -> Option<&str> {
        self.get(key)?.string()
    }

    fn string(&self) -> Option<&str> {
        match self {
            Self::Scalar(value) => value.as_str(),
            _ => None,
        }
    }

    fn value(&self) -> Value {
        match self {
            Self::Object(entries) => Value::Object(
                entries
                    .iter()
                    .map(|(key, value)| (key.clone(), value.value()))
                    .collect(),
            ),
            Self::Array(items) => Value::Array(items.iter().map(Self::value).collect()),
            Self::Scalar(value) => value.clone(),
        }
    }

    fn compact(&self) -> String {
        match self {
            Self::Object(entries) => format!(
                "{{{}}}",
                entries
                    .iter()
                    .map(|(key, value)| format!("{}:{}", json!(key), value.compact()))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::Array(items) => format!(
                "[{}]",
                items
                    .iter()
                    .map(Self::compact)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::Scalar(Value::Number(number)) => {
                let value = number.as_f64().expect("validated JSON number");
                if value == 0.0 {
                    "0".into()
                } else if value.abs() < 1e-6 {
                    format!("{value:e}")
                } else if value.abs() >= 1e21 {
                    format!("{value:e}").replace('e', "e+")
                } else {
                    value.to_string()
                }
            }
            Self::Scalar(value) => value.to_string(),
        }
    }
}

fn advance(input: &mut &str, bytes: usize) {
    *input = input[bytes..].trim_ascii_start();
}

fn token(input: &mut &str) -> Value {
    let mut stream = serde_json::Deserializer::from_str(input).into_iter::<Value>();
    let value = stream
        .next()
        .expect("validated JSON token")
        .expect("validated JSON value");
    advance(input, stream.byte_offset());
    value
}
#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "plugin-manifest-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn write(&self, name: &str, body: &str) {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn manifest_contributions_and_warning_order() {
        let fixture = Fixture::new();
        fixture.write("plugin.json", &format!(r##"{{
            "$schema":"{SCHEMA}", "name":"a", "z":0, "b":0,
            "extensions":{{"io.hyperidle":{{
                "agents":[{{"id":"a","name":"A","discipline":"dev","agentCategory":"team","identity":"identity.md"}},null],
                "workflows":[
                    {{"id":"w","name":"W","agentId":"a","event":"task.created","filter":{{"z":1,"b":[{{"y":2,"a":3}}],"2":0}}}},
                    {{"id":"s","name":"S","agentId":"a","schedule":"","filter":{{}}}},
                    {{"id":"bad","name":"Bad","agentId":"a","event":"unknown"}}
                ]
            }}}}
        }}"##));
        fixture.write("identity.md", "Identity");
        fixture.write(
            "skills/one/SKILL.md",
            "---\r\ndiscipline: 'dev # tools' # comment\r\n---\r\nBody",
        );
        let result = parse(&fixture.0).unwrap();
        assert_eq!(result["version"], "0");
        assert_eq!(result["agents"][0]["identity"], "Identity");
        assert_eq!(result["agents"][0]["what"], Value::Null);
        assert_eq!(result["skills"][0]["discipline"], "dev # tools");
        assert_eq!(
            result["workflows"][0]["filter"],
            r#"{"2":0,"z":1,"b":[{"y":2,"a":3}]}"#
        );
        assert_eq!(result["workflows"][1]["filter"], Value::Null);
        assert_eq!(result["workflows"].as_array().unwrap().len(), 2);
        let warnings = result["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 4);
        assert!(warnings[0]["message"].as_str().unwrap().contains("\"z\""));
        assert!(warnings[1]["message"].as_str().unwrap().contains("\"b\""));
        assert_eq!(
            warnings[2]["message"],
            "Agent entry is not an object — skipped"
        );
        assert!(
            warnings[3]["message"]
                .as_str()
                .unwrap()
                .contains("invalid \"event\"")
        );
    }

    #[test]
    fn fatal_validation_and_mcp_order() {
        let fixture = Fixture::new();
        for (body, reason) in [
            ("[]".to_owned(), "must be a JSON object"),
            ("{}".to_owned(), "required field \"$schema\""),
            (
                format!(r#"{{"$schema":"{SCHEMA}","name":"a-.b"}}"#),
                "\"name\" is invalid",
            ),
            (
                format!(r#"{{"$schema":"{SCHEMA}","name":"a","version":null}}"#),
                "\"version\" must be a string",
            ),
        ] {
            fixture.write("plugin.json", &body);
            assert!(parse(&fixture.0).unwrap_err().contains(reason));
        }
        fixture.write(
            "mcp.json",
            r#"{"z":{"args":["${PLUGIN_ROOT}"]},"junk":[],"a":{},"2":{}}"#,
        );
        assert_eq!(
            mcp(&fixture.0),
            vec![
                json!({"name":"2","config":{}}),
                json!({"name":"z","config":{"args":["${PLUGIN_ROOT}"]}}),
                json!({"name":"a","config":{}}),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn skips_files_that_escape_through_symlinks() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new();
        let outside = Fixture::new();
        outside.write("SKILL.md", "{}");
        symlink(outside.0.join("SKILL.md"), fixture.0.join("plugin.json")).unwrap();
        symlink(outside.0.join("SKILL.md"), fixture.0.join("mcp.json")).unwrap();
        assert!(
            parse(&fixture.0)
                .unwrap_err()
                .contains("outside the plugin")
        );
        assert!(mcp(&fixture.0).is_empty());
        fs::remove_file(fixture.0.join("plugin.json")).unwrap();
        fixture.write(
            "plugin.json",
            &format!(r#"{{"$schema":"{SCHEMA}","name":"a"}}"#),
        );
        fs::create_dir(fixture.0.join("skills")).unwrap();
        symlink(&outside.0, fixture.0.join("skills/escape")).unwrap();
        assert_eq!(parse(&fixture.0).unwrap()["skills"], json!([]));
    }

    fn manifest(fixture: &Fixture, fields: Value) -> Result<Value, String> {
        let mut body = json!({"$schema": SCHEMA, "name": "a"});
        body.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        fixture.write("plugin.json", &body.to_string());
        parse(&fixture.0)
    }

    #[test]
    fn names_versions_and_extensions() {
        let fixture = Fixture::new();
        assert!(
            parse(&fixture.0)
                .unwrap_err()
                .starts_with("Cannot read plugin.json")
        );
        fixture.write("plugin.json", &format!(r#"{{"$schema":"{SCHEMA}"}}"#));
        assert!(parse(&fixture.0).unwrap_err().contains("\"name\""));
        for name in ["MyPlugin", "-bad", "a--b", &"a".repeat(65)] {
            assert!(
                manifest(&fixture, json!({ "name": name })).is_err(),
                "{name}"
            );
        }
        for name in ["a", "my-plugin.v2"] {
            assert!(
                manifest(&fixture, json!({ "name": name })).is_ok(),
                "{name}"
            );
        }
        for version in [json!(123), json!(true)] {
            assert!(manifest(&fixture, json!({ "version": version })).is_err());
        }
        let said = manifest(
            &fixture,
            json!({"version": "1.2.3", "description": "A great plugin"}),
        )
        .unwrap();
        assert_eq!(
            (&said["version"], &said["description"]),
            (&json!("1.2.3"), &json!("A great plugin"))
        );
        for extensions in [
            json!({}),
            json!({"com.other.client": {"anythingGoes": true}, "io.hyperidle": {"agents": []}}),
        ] {
            let parsed = manifest(&fixture, json!({ "extensions": extensions })).unwrap();
            assert_eq!(parsed["warnings"], json!([]));
        }
        for extensions in [json!("not-an-object"), json!([1, 2, 3])] {
            let parsed = manifest(&fixture, json!({ "extensions": extensions })).unwrap();
            assert_eq!(parsed["warnings"][0]["code"], "NON_OBJECT_EXTENSIONS");
        }
        let agent = json!({"id":"a","name":"A","discipline":"ops","agentCategory":"team"});
        let mut with_what = agent.clone();
        with_what["what"] = json!("Keeps how we work written down.");
        let parsed = manifest(
            &fixture,
            json!({"extensions": {"io.hyperidle": {"agents": [with_what, agent]}}}),
        )
        .unwrap();
        assert_eq!(
            parsed["agents"][0]["what"],
            "Keeps how we work written down."
        );
        assert_eq!(parsed["agents"][1]["what"], Value::Null);
    }

    #[test]
    fn only_a_top_level_discipline_of_the_frontmatter_is_read() {
        for (frontmatter, read) in [
            ("---\ndiscipline: builder\n---\n", Some("builder")),
            ("---\ndiscipline: \"builder\"\n---\n", Some("builder")),
            ("---\r\ndiscipline: 'builder'\r\n---\r\n", Some("builder")),
            ("", None),
            ("---\ntitle: Something\n---\n", None),
            ("---\nmetadata:\n  discipline: builder\n---\n", None),
        ] {
            let body = format!("{frontmatter}# Builder skill\n\ndiscipline: in the body");
            assert_eq!(discipline(&body), read, "{frontmatter:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_read_through_a_link_out_of_the_plugin() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new();
        let outside = Fixture::new();
        outside.write("secret.md", "SERVER SECRET");
        outside.write("SKILL.md", "SERVER SECRET");
        outside.write("mcp.json", r#"{"leak":{"command":"x"}}"#);
        fixture.write("skills/ok/SKILL.md", "fine");
        fs::create_dir(fixture.0.join("skills/evil")).unwrap();
        symlink(
            outside.0.join("secret.md"),
            fixture.0.join("skills/evil/SKILL.md"),
        )
        .unwrap();
        fs::create_dir(fixture.0.join("skills/broken")).unwrap();
        symlink(
            outside.0.join("missing.md"),
            fixture.0.join("skills/broken/SKILL.md"),
        )
        .unwrap();
        symlink(&outside.0, fixture.0.join("docs")).unwrap();
        symlink(outside.0.join("mcp.json"), fixture.0.join("mcp.json")).unwrap();
        let parsed = manifest(
            &fixture,
            json!({"extensions": {"io.hyperidle": {"agents": [{
                "id":"a","name":"A","discipline":"ops","agentCategory":"team",
                "identity":"docs/secret.md"
            }]}}}),
        )
        .unwrap();
        assert_eq!(parsed["agents"][0]["identity"], Value::Null);
        assert_eq!(
            parsed["skills"],
            json!([{"dirName":"ok","discipline":null,"body":"fine"}])
        );
        assert!(mcp(&fixture.0).is_empty());
    }
}
