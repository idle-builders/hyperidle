use serde_json::Value;
use tokio_postgres::{Error, Transaction};

/// Tells people about a change. `woke` is whoever the change already told itself:
/// they get no follow of the event on top.
pub async fn stage(
    tx: &Transaction<'_>,
    change: &Value,
    woke: Option<&str>,
) -> Result<Vec<(String, String)>, Error> {
    let actor = change["actor"].as_str().unwrap();
    let id = change["objectId"].as_str().unwrap();
    let at = change["at"].as_str().unwrap();
    let kind = change["kind"].as_str().unwrap();
    let object = change["object"].as_str().unwrap();
    let event = format!("{object}.{kind}");
    if event == "task.created" {
        tx.execute("INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at)
         SELECT gen_random_uuid()::text,id,'task.changed',$2,false,$3,$3 FROM users WHERE id=$1 AND kind='human'
         ON CONFLICT DO NOTHING",&[&actor,&id,&at]).await?;
    }
    let mut members: Vec<String> = vec![];
    let mut starter: Option<String> = None;
    if object == "thread" {
        let Some(row) = tx
            .query_opt(
                "SELECT participants FROM threads WHERE id=$1 AND deleted_at IS NULL",
                &[&id],
            )
            .await?
        else {
            return Ok(vec![]);
        };
        members = crate::conversations::participants(row.try_get(0)?);
    } else if event == "task.changed" {
        if let Some(row) = tx
            .query_opt("SELECT started_by FROM tasks WHERE id=$1", &[&id])
            .await?
        {
            starter = row.try_get(0)?;
        }
    }
    let (reasons, people): (Vec<_>, Vec<_>) =
        crate::concerned::recipients(change, &members, starter.as_deref())
            .into_iter()
            .unzip();
    let visible = crate::document_rows::VISIBLE.replace("$1", "f.user_id");
    let reach=match object {
        "task"=>"EXISTS(SELECT FROM tasks t WHERE t.id=$1 AND (t.owner_agent_id=f.user_id
           OR NOT EXISTS(SELECT FROM user_teams WHERE user_id=f.user_id)
           OR EXISTS(SELECT FROM user_teams WHERE user_id=f.user_id AND team_id=t.team_id)))".into(),
        "user"=>"EXISTS(SELECT FROM users target WHERE target.id=$1 AND (target.id=f.user_id OR target.owner_user_id=f.user_id
           OR EXISTS(SELECT FROM user_teams a WHERE a.user_id=target.id AND
             (NOT EXISTS(SELECT FROM user_teams WHERE user_id=f.user_id)
             OR EXISTS(SELECT FROM user_teams WHERE user_id=f.user_id AND team_id=a.team_id)))))".into(),
        "document"=>format!("EXISTS(SELECT FROM documents d WHERE d.id=$1 AND {visible})"),
        "thread"=>format!("EXISTS(SELECT FROM threads t WHERE t.id=$1 AND t.deleted_at IS NULL AND
           CASE WHEN t.host_kind='document' THEN EXISTS(SELECT FROM documents d WHERE d.id=t.host_id AND {visible})
             ELSE t.host_kind IN ('team','factory') OR f.user_id=ANY($9) END)"),
        _=>return Ok(vec![])
    };
    // A personal reason wins over a broad or scoped subscription for the same change.
    let sql=format!("WITH personal AS (SELECT * FROM unnest($5::text[],$6::text[]) p(reason,person)),
    selected AS (
      SELECT DISTINCT ON(f.user_id) f.user_id,f.id FROM follows f
      JOIN users u ON u.id=f.user_id AND u.kind='human'
      LEFT JOIN personal p ON p.person=f.user_id AND p.reason=f.event
      WHERE NOT f.paused AND f.created_at<$2 AND f.user_id<>$3
      AND (p.person IS NOT NULL OR (f.event=$4 AND f.user_id IS DISTINCT FROM $8::text AND (f.object_id IS NULL OR
       (f.object_id=$1 AND EXISTS(SELECT FROM follows g WHERE g.user_id=f.user_id AND g.event='followed.changed' AND NOT g.paused)))))
      AND {reach}
      ORDER BY f.user_id,p.person IS NULL,f.created_at,f.id
    )
    INSERT INTO inbox(id,user_id,reason,key,object_id,change_id,follow_id,created_at)
    SELECT gen_random_uuid()::text,user_id,'follow','change:'||$7,$1,$7,id,$2 FROM selected
    ON CONFLICT(user_id,key) DO NOTHING RETURNING user_id,id");
    let change_id = change["id"].as_str().unwrap();
    let mut args: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![
        &id, &at, &actor, &event, &reasons, &people, &change_id, &woke,
    ];
    if object == "thread" {
        args.push(&members);
    }
    tx.query(&sql, &args)
        .await?
        .into_iter()
        .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
        .collect()
}
