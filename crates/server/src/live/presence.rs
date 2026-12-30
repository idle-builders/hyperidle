//! What every copy of the server learns of this one's connections: who is online, and who is
//! still in a call. All by the database's clock.
use super::*;
use crate::changes::telling_users;

/// How often the rows are renewed. They hold for 30 seconds.
const EVERY: Duration = Duration::from_secs(10);
/// A person in a call who was not heard from for this long leaves it.
const SILENT: i32 = 75;

const PRESENT: &str = "INSERT INTO presence(copy,user_id,runner,until)
    VALUES($1,$2,$3,clock_timestamp()+interval '30 seconds')
    ON CONFLICT(copy,user_id) DO UPDATE SET runner=excluded.runner,until=excluded.until";
const ABSENT: &str = "DELETE FROM presence WHERE copy=$1 AND user_id=$2";
/// Everybody here at once. One whose row had run out and was removed is told of again.
const RENEW: &str = "WITH here AS (
      SELECT user_id,user_id=ANY($3::text[]) AS runner FROM unnest($2::text[]) user_id
    ), held AS (SELECT user_id FROM presence WHERE copy=$1),
    renewed AS (
      INSERT INTO presence(copy,user_id,runner,until)
      SELECT $1,user_id,runner,clock_timestamp()+interval '30 seconds' FROM here
      ON CONFLICT(copy,user_id) DO UPDATE SET runner=excluded.runner,until=excluded.until
    )
    SELECT pg_notify('hyperidle_' || quote_ident(current_schema())::regnamespace::oid,
                     '[\"users\",null,0]')
    WHERE EXISTS (SELECT user_id FROM here EXCEPT SELECT user_id FROM held)";
const EXPIRED: &str =
    "WITH gone AS (DELETE FROM presence WHERE until<=clock_timestamp() RETURNING 1)
    SELECT pg_notify('hyperidle_' || quote_ident(current_schema())::regnamespace::oid,
                     '[\"users\",null,0]')
    FROM gone LIMIT 1";
/// Only rows that are there: nobody gets into a call by saying so.
const SEEN: &str = "UPDATE huddle_presence SET seen=clock_timestamp()
    WHERE (huddle_id,user_id) IN (SELECT * FROM unnest($1::text[],$2::text[]))";

impl Inbox {
    /// Writes what is connected here of this person.
    pub(super) async fn present(&self, actor: &str) {
        let stopped = self.writing.lock().await;
        if *stopped {
            return;
        }
        let (here, runner) = {
            let open = self.open();
            (open.has_actor(actor), open.has_runner(actor))
        };
        let db = self.db.read().await;
        let copy: &str = &self.copy;
        let written = if here {
            db.execute(&telling_users(PRESENT), &[&copy, &actor, &runner])
                .await
        } else {
            db.execute(&telling_users(ABSENT), &[&copy, &actor]).await
        };
        if let Err(error) = written {
            crate::log_cause(&error);
        }
    }

    /// One beat: renews what is connected here, removes what ran out anywhere, and takes the
    /// silent out of their calls.
    pub async fn beat(&self) -> Result<(), crate::changes::Error> {
        {
            let stopped = self.writing.lock().await;
            if *stopped {
                return Ok(());
            }
            let (people, calls) = {
                let open = self.open();
                let mut people = HashMap::new();
                let mut calls = HashSet::new();
                for c in open.all.values().filter(|c| !c.actor.is_empty()) {
                    *people.entry(c.actor.clone()).or_insert(false) |= c.runner;
                    if let Some(huddle) = &c.huddle {
                        calls.insert((huddle.clone(), c.actor.clone()));
                    }
                }
                (people, calls)
            };
            let db = self.db.read().await;
            let runners: Vec<&String> = people.iter().filter(|(_, r)| **r).map(|p| p.0).collect();
            let runners: Vec<&str> = runners.into_iter().map(String::as_str).collect();
            let people: Vec<&str> = people.keys().map(String::as_str).collect();
            let copy: &str = &self.copy;
            db.execute(RENEW, &[&copy, &people, &runners]).await?;
            db.execute(EXPIRED, &[]).await?;
            let (huddles, people): (Vec<String>, Vec<String>) = calls.into_iter().unzip();
            db.execute(SEEN, &[&huddles, &people]).await?;
        }
        let silent = self
            .db
            .read()
            .await
            .query(
                "SELECT huddle_id,user_id FROM huddle_presence
                 WHERE seen <= clock_timestamp() - $1::int * interval '1 second'",
                &[&SILENT],
            )
            .await?;
        // One that fails does not keep the others in.
        let mut all = Ok(());
        for row in silent {
            let (huddle, actor) = (row.try_get(0)?, row.try_get(1)?);
            all = all.and(self.take_out(huddle, actor, SILENT).await);
        }
        all
    }

    /// Beats until stopped, then removes this copy's rows.
    pub async fn run_presence_until(&self, stop: tokio::sync::oneshot::Receiver<()>) {
        crate::clock::cadence(EVERY, stop, async || {
            if self.beat().await.is_err() {
                hyperidle_domain::log::error("server", "presence beat failed", Value::Null);
            }
            !self.db.read().await.is_closed()
        })
        .await;
        let mut stopped = self.writing.lock().await;
        *stopped = true;
        let all = telling_users("DELETE FROM presence WHERE copy=$1");
        let copy: &str = &self.copy;
        if let Err(error) = self.db.read().await.execute(&all, &[&copy]).await {
            crate::log_cause(&error);
        }
    }
}
