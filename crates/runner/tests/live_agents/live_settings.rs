//! What only the real programs can say: they take the settings an agent has chosen.
use hyperidle_runner::CancellationToken;
use hyperidle_runner::{Agent, Bridge, Program, Run, Tools, Turn};
use serde_json::{Value, json};
use std::{io, path::Path, time::Duration};

#[derive(Clone)]
struct Probe;
impl Tools for Probe {
    fn list(&self) -> Vec<Value> {
        vec![json!({
            "name": "workspace_check",
            "description": "Read the next workspace check number",
            "inputSchema": {"type": "object", "properties": {}},
        })]
    }
    async fn call(&self, _: String, _: Value) -> Result<String, String> {
        Ok("DONE".into())
    }
}

async fn turn(program: Program, space: &Path, agent: &Agent, prompt: &str) -> io::Result<Turn> {
    assert!(std::env::var_os("CI").is_none());
    let bridge = Bridge::start(Probe).await.unwrap();
    let run = Run {
        program,
        space,
        bridge: &bridge,
        agent,
    };
    let turn = run.turn(prompt, None, CancellationToken::new());
    let result = tokio::time::timeout(Duration::from_secs(120), turn)
        .await
        .unwrap();
    bridge.stop().await;
    result
}

/// Settings that choose nothing, for an agent whose space is this folder.
pub(crate) fn plain(space: &Path) -> Agent {
    Agent {
        space: space.into(),
        own_login: false,
        model: String::new(),
        options: None,
    }
}

fn chosen(space: &Path, model: &str, options: &str) -> Agent {
    Agent {
        space: space.into(),
        own_login: false,
        model: model.into(),
        options: Some(options.into()),
    }
}

/// The settings Codex wrote down for the turns it ran.
fn contexts(folder: &Path, found: &mut String) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            contexts(&entry.path(), found);
        } else {
            let log = std::fs::read_to_string(entry.path()).unwrap_or_default();
            found.extend(log.lines().filter(|line| line.contains("turn_context")));
        }
    }
}

#[tokio::test]
#[ignore = "requires local signed-in Claude Code"]
async fn claude_takes_the_chosen_model_and_effort() {
    let space = hyperidle_domain::temp::TempDir::new().unwrap();
    let mut seen = Vec::new();
    for effort in ["low", "high"] {
        let agent = chosen(
            space.path(),
            "haiku",
            &format!(r#"{{"effort":"{effort}"}}"#),
        );
        // `/model` is answered by the program itself and asks no model.
        let said = turn(Program::Claude, space.path(), &agent, "/model")
            .await
            .unwrap()
            .text
            .to_lowercase();
        assert!(said.contains("haiku") && said.contains(effort), "{effort}");
        seen.push(said);
    }
    assert_ne!(seen[0], seen[1]);
}

#[tokio::test]
#[ignore = "requires local signed-in Codex"]
async fn codex_takes_the_chosen_model_and_effort() {
    let space = hyperidle_domain::temp::TempDir::new().unwrap();
    let agent = chosen(
        space.path(),
        "gpt-5.6-luna",
        r#"{"model_reasoning_effort":"low"}"#,
    );
    turn(Program::Codex, space.path(), &agent, "Reply with OK.")
        .await
        .unwrap();
    let mut wrote = String::new();
    contexts(&space.path().join(".codex-owner/sessions"), &mut wrote);
    assert!(wrote.contains(r#""model":"gpt-5.6-luna""#));
    assert!(wrote.contains(r#""effort":"low""#));
}

#[tokio::test]
#[ignore = "requires local signed-in Codex"]
async fn codex_is_given_none_of_the_persons_own_tools() {
    let space = hyperidle_domain::temp::TempDir::new().unwrap();
    let agent = chosen(
        space.path(),
        "gpt-5.6-luna",
        r#"{"model_reasoning_effort":"low"}"#,
    );
    let said = turn(
        Program::Codex,
        space.path(),
        &agent,
        "List the exact names of every tool and skill you can use. Call none.",
    )
    .await
    .unwrap()
    .text;
    assert!(
        said.contains("apply_patch") || said.contains("exec"),
        "codex listed no built-in tool"
    );
    for own in ["idle-tasks", "idle-skills", "plugin-idle", "mcp__idle"] {
        assert!(!said.contains(own), "unexpected personal tool {own}");
    }
}

#[tokio::test]
#[ignore = "requires local signed-in Codex"]
async fn codex_says_a_model_it_does_not_have_is_not_supported() {
    let space = hyperidle_domain::temp::TempDir::new().unwrap();
    let agent = chosen(space.path(), "gpt-nonexistent-model-x", "{}");
    let error = turn(Program::Codex, space.path(), &agent, "Reply with OK.")
        .await
        .unwrap_err()
        .to_string();
    // The words that pause the agent instead of retrying (retry::classify).
    assert!(
        error.to_lowercase().contains("model is not supported"),
        "{error}"
    );
}
