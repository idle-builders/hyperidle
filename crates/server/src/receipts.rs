//! A write whose reply was lost can be sent again. The key and the reply are stored in
//! the transaction that makes the change, so the second one answers without writing.
use crate::Failure;
use hyperidle_domain::sha::Sha256;
use hyperidle_domain::uuid::is_uuid;
use hyperidle_http::Headers;
use hyperidle_pg::Transaction;
use serde_json::{Value, json};

/// The key and what was asked under it. Without a key there is neither.
pub struct Receipt(Option<(String, Vec<u8>)>);

fn refused(code: &str, message: &str) -> Failure {
    (
        422,
        json!({"ok":false,"problems":[{"code":code,"message":message}]}),
    )
}

pub fn key(headers: &Headers) -> Result<Option<String>, Failure> {
    let mut values = headers.all("x-hyperidle-write");
    let Some(value) = values.next() else {
        return Ok(None);
    };
    match crate::visible(value) {
        Some(key) if is_uuid(key) && values.next().is_none() => Ok(Some(key.to_owned())),
        _ => Err(refused(
            "invalid_write_key",
            "The write key must be a UUID.",
        )),
    }
}

impl Receipt {
    pub fn new(key: Option<String>, action: &str, input: &Value) -> Self {
        // A new runner secret is shown once and never stored.
        let key = key.filter(|_| input["key"] != "new");
        Self(key.map(|key| (key, Sha256::digest(format!("{action}\n{input}")).to_vec())))
    }

    pub async fn seen(&self, tx: &Transaction<'_>, actor: &str) -> Result<Option<Value>, Failure> {
        let Some((key, request)) = &self.0 else {
            return Ok(None);
        };
        // Another copy may still be writing this key. Read its receipt in a fresh
        // statement after it commits, before taking any document or other row locks.
        tx.query_one(
            "SELECT pg_advisory_xact_lock(hashtextextended($1::text::uuid::text, 0))",
            &[key],
        )
        .await
        .map_err(crate::internal)?;
        let row = tx
            .query_opt(
                "SELECT request,reply FROM write_receipts WHERE user_id=$1 AND key=$2::text::uuid AND at>=now()-interval '1 day'",
                &[&actor, key],
            )
            .await
            .map_err(crate::internal)?;
        let Some(row) = row else {
            return Ok(None);
        };
        if &row.get::<_, Vec<u8>>(0) != request {
            return Err(refused(
                "write_key_reused",
                "This write key belongs to a different change.",
            ));
        }
        serde_json::from_str(row.get(1))
            .map(Some)
            .map_err(crate::internal)
    }

    pub async fn keep(
        &self,
        tx: &Transaction<'_>,
        actor: &str,
        reply: &Value,
    ) -> Result<(), Failure> {
        let Some((key, request)) = &self.0 else {
            return Ok(());
        };
        tx.execute(
            "DELETE FROM write_receipts WHERE at<now()-interval '1 day'",
            &[],
        )
        .await
        .map_err(crate::internal)?;
        tx.execute(
            "INSERT INTO write_receipts(user_id,key,request,reply) VALUES($1,$2::text::uuid,$3,$4)",
            &[&actor, key, request, &reply.to_string()],
        )
        .await
        .map_err(crate::internal)?;
        Ok(())
    }
}
