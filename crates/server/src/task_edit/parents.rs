//! A parent whose parts are all done or stopped finishes by itself, all the way
//! up, and the task at the top asks a person to confirm shipping.
use super::{Graph, SYSTEM, follows};
use crate::changes::Error;
use serde_json::{Value, json};
use time::OffsetDateTime;

impl Graph<'_> {
    pub(super) async fn finish_parents(&mut self, id: &str) -> Result<(), Error> {
        let above = self
            .tx
            .query(
                "WITH RECURSIVE chain AS (
                   SELECT id,parent_task_id,0 depth,ARRAY[id] visited FROM tasks WHERE id=$1
                   UNION ALL
                   SELECT t.id,t.parent_task_id,c.depth+1,c.visited||t.id
                   FROM chain c JOIN tasks t ON t.id=c.parent_task_id
                   WHERE c.depth<32 AND NOT (t.id=ANY(c.visited))
                 )
                 SELECT id FROM chain WHERE depth>0 ORDER BY depth",
                &[&id],
            )
            .await?;
        for r in above {
            let parent: &str = r.try_get(0)?;
            let row = self
                .tx
                .query_one(
                    "SELECT state,done_when,parent_task_id IS NULL,thread_id FROM tasks WHERE id=$1",
                    &[&parent],
                )
                .await?;
            // Finished already, or waiting for its verdict.
            if matches!(row.try_get(0)?, "done" | "killed" | "review") {
                continue;
            }
            let parts = self
                .tx
                .query_one(
                    "SELECT count(*) FILTER (WHERE state='done'),
                            count(*) FILTER (WHERE state='killed'),
                            count(*) FROM tasks WHERE parent_task_id=$1",
                    &[&parent],
                )
                .await?;
            let (done, killed, total): (i64, i64, i64) =
                (parts.try_get(0)?, parts.try_get(1)?, parts.try_get(2)?);
            if total == 0 || done + killed < total {
                break;
            }
            let lines = crate::task_rows::criteria(&json!(row.try_get::<_, Option<&str>>(1)?));
            let reviewed = lines
                .as_array()
                .into_iter()
                .flatten()
                .any(|line| line["by"] == "review" && line["state"] != "met");
            // A person's review line holds the parent open; only the card moves it.
            if !reviewed {
                let now = crate::timestamp(OffsetDateTime::now_utc());
                let input = json!({"id":parent,"state":"done"});
                if !self.follow(SYSTEM, input, &now).await? {
                    break;
                }
            }
            if row.try_get(2)? {
                let message = json!({
                    "threadId": row.try_get::<_, &str>(3)?,
                    // The same key each time: asking again changes nothing.
                    "clientKey": format!("propagation-ship-{parent}"),
                    "review": {
                        "taskId": parent,
                        "title": "Confirm shipping?",
                        "reasoning": [format!(
                            "All subtasks on this task are complete: {done} done, {killed} killed, {total} total."
                        )],
                    },
                });
                self.ask(&message).await?;
            }
        }
        Ok(())
    }

    async fn ask(&mut self, message: &Value) -> Result<(), Error> {
        let now = crate::timestamp(OffsetDateTime::now_utc());
        let send = Box::pin(crate::send::write(
            self.tx,
            SYSTEM,
            message,
            &Value::Null,
            &now,
        ));
        if let Some(sent) = follows(self.tx, send).await? {
            self.events.extend(sent.changes);
            self.nudges.extend(sent.nudges);
        }
        Ok(())
    }
}
