use super::*;
use axum::{body::Bytes, extract::rejection::BytesRejection};

pub(super) fn field(body: &Value, key: &str) -> Option<String> {
    let text = body[key]
        .as_str()?
        .trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'));
    (1..=80)
        .contains(&text.chars().count())
        .then(|| text.to_owned())
}

fn bad_start() -> Failure {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":"Give your name and your company's name.","code":"VALIDATION_ERROR"})),
    )
}

fn conflict() -> Failure {
    (
        StatusCode::CONFLICT,
        Json(json!({"error":"HyperIdle has already started here.","code":"CONFLICT"})),
    )
}

pub(super) async fn create(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, digest)): Extension<AuthenticatedUser>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let bytes = body.map_err(|e| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({"error":"Request body too large","code":"PAYLOAD_TOO_LARGE"})),
            )
        } else {
            bad_start()
        }
    })?;
    let body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let (Some(name), Some(company)) = (field(&body, "name"), field(&body, "company")) else {
        return Err(bad_start());
    };
    if !actor.is_empty() {
        return Err(conflict());
    }
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(|_| unavailable())?;
    // Also serialize with ordinary user creation on another server connection.
    tx.batch_execute("LOCK TABLE users IN SHARE ROW EXCLUSIVE MODE")
        .await
        .map_err(|_| unavailable())?;
    if tx
        .query_opt(
            "SELECT 1 FROM users WHERE kind='human' OR key_hash=$1 LIMIT 1",
            &[&digest],
        )
        .await
        .map_err(|_| unavailable())?
        .is_some()
    {
        tx.rollback().await.map_err(|_| unavailable())?;
        return Err(conflict());
    }
    let at = now();
    let result = async {
        let person = user_edit::write(
            &tx,
            &actor,
            &json!({"kind":"human","name":name,"role":"founder","teams":[company]}),
            &at,
        )
        .await
        .map_err(|_| unavailable())?;
        let id = person.data["user"]["id"].as_str().ok_or_else(unavailable)?;
        tx.query_one(
            "UPDATE users SET key_hash=$2 WHERE id=$1 RETURNING id",
            &[&id, &digest],
        )
        .await
        .map_err(|_| unavailable())?;
        let thread = adjust::write(&tx, id, &json!({"title":"Getting started"}), &at, false)
            .await
            .map_err(|_| unavailable())?;
        Ok((person, thread))
    }
    .await;
    let (person, thread) = match result {
        Ok(pair) => pair,
        Err(err) => {
            tx.rollback().await.map_err(|_| unavailable())?;
            return Err(err);
        }
    };
    tx.commit().await.map_err(|_| unavailable())?;
    drop(db);
    for (recipient, id) in person.notices {
        ws.inbox.inserted(recipient, id)
    }
    for topic in person.topics {
        ws.inbox.changed(topic)
    }
    for event in thread.events {
        event.publish(&ws.inbox)
    }
    Ok(Json(json!({"threadId":thread.view["thread"]["id"]})))
}
