use crate::Server;
use rmcp::{RoleServer, ServerHandler, model::*, service::RequestContext};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio_postgres::Client;

#[derive(Clone)]
pub struct Actions {
    pub(crate) gate: crate::returns::Gate,
    local: Arc<Client>,
    addr: Server,
    agent: String,
    pub(crate) context: Value,
    catalog: Arc<Vec<Tool>>,
    http: ureq::Agent,
}

fn error(code: &str, message: impl Into<String>) -> Value {
    json!({"code": code, "error": message.into()})
}

fn unavailable() -> Value {
    error("unavailable", "Workspace unavailable.")
}

fn format_validation_error(reply: &Value) -> Option<Value> {
    if reply.get("code").and_then(Value::as_str) != Some("VALIDATION_ERROR") {
        return None;
    }
    if let Some(issues) = reply
        .get("details")
        .and_then(|d| d.get("issues"))
        .and_then(Value::as_array)
    {
        let mut parts = Vec::with_capacity(issues.len());
        for issue in issues {
            let msg = issue
                .get("message")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())?;
            let path = issue
                .get("path")
                .and_then(Value::as_array)
                .map(|segs| {
                    segs.iter()
                        .filter_map(|s| match s {
                            Value::String(text) => Some(text.clone()),
                            Value::Number(num) => Some(num.to_string()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join(".")
                })
                .unwrap_or_default();
            if path.is_empty() {
                parts.push(msg.to_owned());
            } else {
                parts.push(format!("{path}: {msg}"));
            }
        }
        if !parts.is_empty() {
            return Some(error("INVALID_INPUT", parts.join("; ")));
        }
    }
    let message = reply
        .get("error")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    Some(error("INVALID_INPUT", message))
}

fn parse_refusal(reply: &Value) -> Value {
    let Some(problems) = reply.get("problems").and_then(Value::as_array) else {
        return unavailable();
    };
    let mut messages = Vec::with_capacity(problems.len());
    for problem in problems {
        if problem.get("code").and_then(Value::as_str).is_none() {
            return unavailable();
        }
        let Some(message) = problem.get("message").and_then(Value::as_str) else {
            return unavailable();
        };
        messages.push(message);
    }
    let code = problems
        .first()
        .and_then(|p| p.get("code").and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .unwrap_or("problem");
    error(code, messages.join("; "))
}

impl Actions {
    pub fn new(
        local: Arc<Client>,
        addr: impl Into<Server>,
        agent: &str,
        session: &str,
        task: Option<&str>,
        thread: Option<&str>,
    ) -> Result<Self, serde_json::Error> {
        let catalog = Arc::new(serde_json::from_str(include_str!("actions.json"))?);
        let http = crate::server::http(Duration::from_secs(30));
        Ok(Self {
            gate: crate::returns::Gate::new(task, thread.is_some_and(|s| !s.is_empty()), agent),
            local,
            addr: addr.into(),
            agent: agent.into(),
            context: json!({
                "sessionId": session,
                "taskId": task.filter(|s| !s.is_empty()),
                "threadId": thread.filter(|s| !s.is_empty()),
            }),
            catalog,
            http,
        })
    }
    pub fn tools(&self) -> &[Tool] {
        &self.catalog
    }
    pub async fn call(&self, name: &str, args: Value) -> Result<Value, Value> {
        if self.get_tool(name).is_none() {
            return Err(error("NOT_FOUND", format!("Unknown tool: {name}")));
        }
        if name == "return_status" {
            return Ok(self.gate.status());
        }
        if !self.addr.allowed() {
            return Err(unavailable());
        }
        let row = self
            .local
            .query_opt(
                "SELECT agent_key FROM agent_runner_keys WHERE agent_id=$1 AND moved_away=0 AND btrim(agent_key)<>''",
                &[&self.agent],
            )
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(|| error("no_key", "This agent has no key on this computer yet."))?;
        let key: String = row.try_get(0).map_err(|_| unavailable())?;
        if key.trim().is_empty() {
            return Err(error(
                "no_key",
                "This agent has no key on this computer yet.",
            ));
        }
        let args = if args.is_null() { json!({}) } else { args };
        let ask = name == "send_message"
            && (args.get("review").is_some_and(|v| !v.is_null())
                || args.get("questionnaire").is_some_and(|v| !v.is_null()));
        let url = self.addr.api(&format!("actions/{name}"));
        let http = self.http.clone();
        let context = self.context.to_string();
        let body = args.to_string();
        let data = tokio::task::spawn_blocking(move || {
            let mut response = http
                .post(url)
                .header("X-API-Key", key)
                .header("Content-Type", "application/json")
                .header("X-HyperIdle-Run", context)
                .send(body.as_str())
                .map_err(|_| unavailable())?;
            let status = response.status().as_u16();
            let bytes = response
                .body_mut()
                .with_config()
                .limit(32 * 1024 * 1024)
                .read_to_vec()
                .map_err(|_| unavailable())?;
            let mut reply: Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
            match (status, reply.get("ok").and_then(Value::as_bool)) {
                (200, Some(true)) => reply
                    .as_object_mut()
                    .and_then(|obj| obj.remove("data"))
                    .ok_or_else(unavailable),
                (422 | 403, Some(false)) => Err(parse_refusal(&reply)),
                (400, None) => Err(format_validation_error(&reply).unwrap_or_else(unavailable)),
                _ => Err(unavailable()),
            }
        })
        .await
        .map_err(|_| unavailable())??;
        if ask
            && let Some(id) = data
                .get("message")
                .and_then(|m| m.get("id"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        {
            let session = self
                .context
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(unavailable)?;
            self.local
                .execute(
                    "INSERT INTO review_sessions(id,review_message_id,session_id,created_at) \
                     VALUES(gen_random_uuid()::text,$1,$2,to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')) \
                     ON CONFLICT(review_message_id) DO NOTHING",
                    &[&id, &session],
                )
                .await
                .map_err(|_| unavailable())?;
        }
        self.gate.observe(name, &args);
        // Recovery must not repeat work the agent already handed in. The action itself
        // succeeded, so a failed save here must not make the agent try it again.
        if self.gate.returned()
            && self
                .local
                .execute(
                    "UPDATE sessions SET outcome='completed' WHERE id=$1 AND state='active' AND outcome IS NULL",
                    &[&self.context["sessionId"].as_str()],
                )
                .await
                .is_err()
        {
            hyperidle_domain::log::warn(
                "run-orchestration.runtime",
                "Could not record returned work",
                serde_json::Value::Null,
            );
        }
        Ok(data)
    }
}

impl ServerHandler for Actions {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("hyperidle", env!("CARGO_PKG_VERSION")))
    }
    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.catalog.iter().find(|t| t.name == name).cloned()
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(
            self.catalog.as_ref().clone(),
        ))
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        Ok(match self
            .call(
                &request.name,
                Value::Object(request.arguments.unwrap_or_default()),
            )
            .await
        {
            Ok(data) => CallToolResult::success(vec![ContentBlock::text(data.to_string())]),
            Err(error) => CallToolResult::error(vec![ContentBlock::text(error.to_string())]),
        }
        .into())
    }
}
