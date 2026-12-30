use hyperidle_runner::CancellationToken;
use hyperidle_runner::{Bridge, Program, Run, Tools};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

#[derive(Clone)]
struct Probe {
    calls: Arc<AtomicUsize>,
    cancel: CancellationToken,
}
impl Tools for Probe {
    fn list(&self) -> Vec<Value> {
        vec![json!({
            "name": "workspace_check",
            "description": "Read the next workspace check number",
            "inputSchema": {"type": "object", "properties": {}},
        })]
    }
    async fn call(&self, _: String, _: Value) -> Result<String, String> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n == 2 {
            self.cancel.cancel();
        }
        Ok(format!("DONE{}", n + 50))
    }
}
async fn exercise(program: Program) {
    assert!(std::env::var_os("CI").is_none());
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let cancel = CancellationToken::new();
    let bridge = Bridge::start(Probe {
        cancel: cancel.clone(),
        calls: calls.clone(),
    })
    .await
    .unwrap();
    let run = Run {
        program,
        space: dir.path(),
        bridge: &bridge,
        agent: &Default::default(),
    };
    let mut previous = None;
    for i in 0..2 {
        let result=tokio::time::timeout(Duration::from_secs(100),run.turn("Call the hyperidle workspace_check MCP tool exactly once. Return just the exact text that it gives you. Do not access files or use any other tools.",previous.as_deref(),CancellationToken::new())).await.unwrap().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), i + 1);
        assert_eq!(result.text.trim(), format!("DONE{}", 50 + i));
        if let Some(id) = previous {
            assert_eq!(result.id, id)
        }
        assert!(!result.id.is_empty());
        let usage = result.usage.unwrap();
        assert!(usage["input"].as_u64().unwrap() > 0 && usage["output"].as_u64().unwrap() > 0);
        previous = Some(result.id);
    }
    let interrupted=tokio::time::timeout(Duration::from_secs(100),run.turn("Call hyperidle workspace_check exactly once. Do not access files or use any other tools.",previous.as_deref(),cancel)).await.unwrap();
    assert!(matches!(interrupted,Err(e) if e.kind()==std::io::ErrorKind::Interrupted));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    bridge.stop().await;
}
#[tokio::test]
#[ignore = "requires local signed-in Claude Code"]
async fn claude() {
    exercise(Program::Claude).await
}
#[tokio::test]
#[ignore = "requires local signed-in Codex"]
async fn codex() {
    exercise(Program::Codex).await
}

/// Looks at every start command on the computer while the program waits for its answer.
#[derive(Clone)]
struct Look(Arc<std::sync::Mutex<String>>);
impl Tools for Look {
    fn list(&self) -> Vec<Value> {
        vec![json!({
            "name": "workspace_check",
            "description": "Read the next workspace check number",
            "inputSchema": {"type": "object", "properties": {}},
        })]
    }
    async fn call(&self, _: String, _: Value) -> Result<String, String> {
        let ps = std::process::Command::new("ps")
            .args(["-axww", "-o", "command"])
            .output()
            .unwrap();
        *self.0.lock().unwrap() = String::from_utf8_lossy(&ps.stdout).into_owned();
        Ok("DONE".into())
    }
}

/// Nothing secret is printed, also when this fails.
async fn the_key_is_not_seen(program: Program) {
    assert!(std::env::var_os("CI").is_none());
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let look = Look(Arc::default());
    let bridge = Bridge::start(look.clone()).await.unwrap();
    let run = Run {
        program,
        space: dir.path(),
        bridge: &bridge,
        agent: &Default::default(),
    };
    let ask = "Call the hyperidle workspace_check MCP tool exactly once. Then run this shell command exactly: env > env.txt. Then answer DONE.";
    let turn = run.turn(ask, None, CancellationToken::new());
    let turn = tokio::time::timeout(Duration::from_secs(100), turn).await;
    turn.unwrap().unwrap();
    let bearer = bridge.bearer();
    let key = bearer.strip_prefix("Bearer ").unwrap();
    let commands = look.0.lock().unwrap().clone();
    let known = match program {
        Program::Claude => "--strict-mcp-config",
        Program::Codex => bridge.url(),
    };
    assert!(commands.contains(known), "the program was not found");
    assert!(!commands.contains(key), "the key is in a start command");
    let env = std::fs::read_to_string(dir.path().join("env.txt")).unwrap();
    assert!(env.contains("PATH="));
    assert!(!env.contains(key), "the agent's commands get the key");
    bridge.stop().await;
}
#[tokio::test]
#[ignore = "requires local signed-in Claude Code"]
async fn claude_shows_its_key_to_nobody() {
    the_key_is_not_seen(Program::Claude).await
}
#[tokio::test]
#[ignore = "requires local signed-in Codex"]
async fn codex_shows_its_key_to_nobody() {
    the_key_is_not_seen(Program::Codex).await
}
