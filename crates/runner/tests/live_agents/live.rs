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
