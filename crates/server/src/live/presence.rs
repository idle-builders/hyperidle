//! What every copy of the server learns of this one's connections: who is online, and who is
//! still in a call. All by the database's clock.
use super::*;

fn telling_users(write: &str) -> String {
    format!(
        r#"WITH done(changed) AS ({write})
        SELECT pg_notify('hyperidle_' || quote_ident(current_schema())::regnamespace::oid,
                         '["users",null,0]') FROM done WHERE changed LIMIT 1"#
    )
}

/// How often the rows are renewed. They hold for 30 seconds.
const EVERY: Duration = Duration::from_secs(10);
/// A person in a call who was not heard from for this long leaves it.
const SILENT: i32 = 75;

const PRESENT: &str = "INSERT INTO presence(copy,user_id,runner,until)
    VALUES($1,$2,$3,clock_timestamp()+interval '30 seconds')
    ON CONFLICT(copy,user_id) DO UPDATE SET runner=excluded.runner,until=clock_timestamp()+interval '30 seconds' RETURNING true";
const ABSENT: &str = "DELETE FROM presence WHERE copy=$1 AND user_id=$2 RETURNING true";
const RENEW: &str = "INSERT INTO presence(copy,user_id,runner,until)
    SELECT $1,user_id,user_id=ANY($3::text[]),clock_timestamp()+interval '30 seconds'
    FROM unnest($2::text[]) user_id ORDER BY user_id
    ON CONFLICT(copy,user_id) DO UPDATE SET runner=excluded.runner,
        until=clock_timestamp()+interval '30 seconds'
    RETURNING old.until IS NULL OR old.until<=clock_timestamp() OR old.runner<>new.runner";
/// Another copy may be renewing or removing the same rows: whoever has them is right.
const EXPIRED: &str = "DELETE FROM presence WHERE (copy,user_id) IN (
    SELECT copy,user_id FROM presence WHERE until<=clock_timestamp()
    ORDER BY copy,user_id FOR UPDATE SKIP LOCKED) RETURNING true";
/// Only rows that are there: nobody gets into a call by saying so.
const SEEN: &str = "UPDATE huddle_presence SET seen=clock_timestamp()
    WHERE (huddle_id,user_id) IN (
        SELECT huddle_id,user_id FROM huddle_presence
        WHERE (huddle_id,user_id) IN (SELECT * FROM unnest($1::text[],$2::text[]))
        ORDER BY huddle_id,user_id FOR UPDATE)";

impl Inbox {
    /// The caller holds `writing` until the database has answered.
    pub(super) async fn present(&self, actor: &str) -> bool {
        let (here, runner) = {
            let open = self.open();
            if open.stopping {
                return false;
            }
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
            return false;
        }
        true
    }

    /// One beat: renews what is connected here, removes what ran out anywhere, and takes the
    /// silent out of their calls.
    pub async fn beat(&self) -> Result<(), crate::changes::Error> {
        {
            let _writing = self.writing.lock().await;
            let (people, calls) = {
                let open = self.open();
                if open.stopping {
                    return Ok(());
                }
                let mut people = HashMap::new();
                let mut calls = HashSet::new();
                for c in open.all.values().filter(|c| !c.actor.is_empty()) {
                    *people.entry(c.actor.clone()).or_insert(false) |= c.runner;
                    if let Some((huddle, _)) = &c.huddle {
                        calls.insert((huddle.clone(), c.actor.clone()));
                    }
                }
                (people, calls)
            };
            let db = self.db.read().await;
            let runners: Vec<&str> = people
                .iter()
                .filter(|(_, r)| **r)
                .map(|(id, _)| id.as_str())
                .collect();
            let people: Vec<&str> = people.keys().map(String::as_str).collect();
            let copy: &str = &self.copy;
            db.execute(&telling_users(RENEW), &[&copy, &people, &runners])
                .await?;
            db.execute(&telling_users(EXPIRED), &[]).await?;
            let (huddles, people): (Vec<String>, Vec<String>) = calls.into_iter().unzip();
            db.execute(SEEN, &[&huddles, &people]).await?;
            db.execute(
                "DELETE FROM signals WHERE id IN (
                    SELECT id FROM signals WHERE at < clock_timestamp() - interval '1 minute'
                    ORDER BY id FOR UPDATE SKIP LOCKED)",
                &[],
            )
            .await?;
        }
        let silent = self
            .db
            .read()
            .await
            .query(
                "SELECT huddle_id,user_id,join_id FROM huddle_presence
                 WHERE seen <= clock_timestamp() - $1::int * interval '1 second'",
                &[&SILENT],
            )
            .await?;
        // One that fails does not keep the others in.
        let mut all = Ok(());
        for row in silent {
            let (huddle, actor) = (row.try_get(0)?, row.try_get(1)?);
            all = all.and(self.take_out(huddle, actor, SILENT, row.try_get(2)?).await);
        }
        all
    }

    /// Freeze arrivals and departures even if a beat is waiting for the database.
    pub fn stop_presence(&self) {
        self.open().stopping = true;
    }

    /// Beats until stopped, then gives this copy's rows ten more seconds: who connects to another
    /// copy in that time is never offline, and whoever does not runs out.
    pub async fn run_presence_until(&self, stop: tokio::sync::oneshot::Receiver<()>) {
        crate::clock::cadence(EVERY, stop, async || {
            if self.beat().await.is_err() {
                hyperidle_domain::log::error("server", "presence beat failed", Value::Null);
            }
            !self.db.read().await.is_closed()
        })
        .await;
        let _writing = self.writing.lock().await;
        let last =
            "UPDATE presence SET until=clock_timestamp()+interval '10 seconds' WHERE copy=$1";
        let copy: &str = &self.copy;
        if let Err(error) = self.db.read().await.execute(last, &[&copy]).await {
            crate::log_cause(&error);
        }
    }
}
