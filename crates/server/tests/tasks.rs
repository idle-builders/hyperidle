use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn task_needs_follow_visibility() {
    let (db, driver) = tokio_postgres::connect(
        &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
        tokio_postgres::NoTls,
    )
    .await
    .unwrap();
    tokio::spawn(driver);
    db.batch_execute(r#"set search_path=pg_temp;
create temp table users(id text,key_hash text,owner_user_id text,run boolean default false,status text default 'active');
insert into users values('me',encode(sha256('person'),'hex'),null);
create temp table threads(id text,host_kind text,host_id text,participants text,deleted_at text);
insert into threads values('shown','team','t','[]',null),('hidden','user','other','["other"]',null);
create temp table documents(id text,parent_kind text,scope_kind text,scope_id text,slot text);
create temp table messages(thread_id text,type text,resolved_at text);
insert into messages values('shown','review',null),('shown','questionnaire','2025'),('hidden','questionnaire',null);
create temp table tasks(id text, team_id text, owner_agent_id text, title text, description text, state text, dependencies text, thread_id text, notes text, created_at text, updated_at text, outcome_verdict text, outcome_recorded_at text, outcome_recorded_by text, parent_task_id text, tokens_actual_json text, source_document_id text, completed_at text, outcome_summary text, position integer, done_when text, reasons text, paused text, started_by text, description_format text, workflow_id text, review_message_id text, archived_at text, workflow_step_id text);
insert into tasks(id,thread_id,state,title,position,owner_agent_id) values('a','shown','accepted','First',0,'bot'),('b','hidden','accepted','Second',1,'bot'),('c','shown','done','Third',2,'bot'),('d','hidden','blocked','Last',3,'bot');
update tasks set created_at='2025',updated_at='2026',description_format='markdown',done_when='[]',reasons='[]',dependencies='[]',team_id='t';"#).await.unwrap();
    db.batch_execute(r#"alter table documents add parent_id text, add position integer, add title text;
    insert into documents(id,parent_kind,parent_id,title,position) values ('z','task','b','Z',1),('x','task','b','A',1),('other','task','c','Other',0);
    update tasks set parent_task_id=case id when 'b' then 'c' when 'a' then 'b' when 'd' then 'a' end,
    tokens_actual_json=case id when 'c' then '{"byTier":{"one":{"in":100}}}' when 'a' then '{"byTier":{"x":{"in":2,"out":3}}}' else 'bad' end;"#).await.unwrap();
    let app = hyperidle_server::router(
        hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(db))),
        "deployment",
        "1",
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let call_raw = async |action: &str, key: Option<&str>, raw_body: &str| {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let auth = key
            .map(|k| format!("X-API-Key: {k}\r\n"))
            .unwrap_or_default();
        let req = format!(
            "POST /api/actions/{action} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{auth}Connection: close\r\n\r\n{raw_body}",
            raw_body.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        (
            head.split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<u16>()
                .unwrap(),
            serde_json::from_str::<Value>(body).unwrap(),
        )
    };
    let call =
        async |input: Value| call_raw("search_tasks", Some("person"), &input.to_string()).await;
    let (status, body) = call(json!({"ownerAgentId":"bot"})).await;
    assert_eq!(status, 200, "{body}");
    let needs = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["need"].clone())
        .collect::<Vec<_>>();
    assert_eq!(json!(needs), json!(["review", null, null, "stuck"]));
    assert_eq!(
        call(json!({"ids":["a"],"excludeIds":["a"]})).await.1["data"],
        json!([])
    );
    for invalid in [
        json!({"state":"invalid"}),
        json!({"limit":0}),
        json!({"ids":[null]}),
        json!({"excludeKilled":1}),
        json!({"key":true}),
    ] {
        assert_eq!(call(invalid).await.0, 400);
    }
    for limit in [-1e17, 1e17] {
        let (status, body) = call(json!({"limit":limit})).await;
        assert_eq!(status, 400);
        let issues = body["details"]["issues"].as_array().unwrap();
        assert_eq!(issues.len(), if limit < 0. { 2 } else { 1 });
        assert_eq!(
            issues[0]["note"],
            "Integers must be within the safe integer range."
        );
    }
    let open = async |v: Value| call_raw("open_task", Some("person"), &v.to_string()).await;
    let (status, body) = open(json!({"id":"b"})).await;
    assert_eq!(status, 200, "{body}");
    let d = &body["data"];
    assert_eq!(d["ancestors"][0]["id"], "c");
    assert_eq!(d["task"]["need"], Value::Null);
    assert_eq!(d["children"][0]["children"][0]["need"], "stuck");
    assert_eq!(d["openBelow"], json!({"input":0,"review":1}));
    assert_eq!(d["tokensActualRollup"], 5);
    assert_eq!(d["attachments"], json!(["x", "z"]));
    assert_eq!(open(json!({"id":"missing"})).await.0, 422);
    assert_eq!(open(json!({"id":null})).await.0, 400);
    assert_eq!(open(json!({"id":"a","unknown":true})).await.0, 400);
    assert_eq!(call_raw("open_task", None, "{}").await.0, 401);
    server.abort();
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn task_search_filters_parsing_visibility_and_contract() {
    let pg = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let (db, driver) = tokio_postgres::connect(&pg, tokio_postgres::NoTls)
        .await
        .unwrap();
    let driver = tokio::spawn(driver);
    let q = "select count(*) from information_schema.columns where table_schema='public' and table_name='tasks'";
    let schema_cols: i64 = db.query_one(q, &[]).await.unwrap().get(0);
    db.batch_execute(
        r#"set search_path=pg_temp;
create temp table users(id text,key_hash text,owner_user_id text,run boolean default false,status text default 'active');
insert into users values('me',encode(sha256('person'),'hex'),null),('mine',null,'me');
create temp table documents(id text,parent_kind text,scope_kind text,scope_id text,slot text);
insert into documents values('doc_mine',null,'user','mine','ordinary'),('doc_priv',null,'user','other','ordinary'),('doc_task','task','user','other','ordinary');
create temp table threads(id text,host_kind text,host_id text,participants text,deleted_at text);
insert into threads values('th_team','team','t1','[]',null),('th_fac','factory','f','[]',null),('th_dm_ok','user','u','["me","other"]',null),('th_dm_no','user','u','["other"]',null),('th_del','team','t1','[]','2025-01-01'),('th_doc_ok','document','doc_mine','[]',null),('th_doc_task','document','doc_task','[]',null),('th_doc_no','document','doc_priv','["me"]',null);
create temp table messages(thread_id text,type text,resolved_at text);
insert into messages values('th_team','review',null),('th_team','questionnaire',null),('th_team','text',null),('th_fac','review',null),('th_fac','questionnaire','2025-01-02'),('th_dm_ok','review','2025-01-02'),('th_dm_no','questionnaire',null),('th_del','questionnaire',null),('th_doc_ok','questionnaire',null),('th_doc_task','review',null),('th_doc_no','questionnaire',null);
create temp table tasks(id text primary key,team_id text not null,owner_agent_id text,title text not null,description text,state text not null,dependencies text,thread_id text not null,notes text,created_at text not null,updated_at text not null,outcome_verdict text,outcome_recorded_at text,outcome_recorded_by text,parent_task_id text,tokens_actual_json text,source_document_id text,completed_at text,outcome_summary text,position integer not null default 0,done_when text not null default '[]',reasons text not null default '[]',paused text,started_by text,description_format text not null default 'markdown',workflow_id text,review_message_id text,archived_at text,workflow_step_id text);
insert into tasks(id,parent_task_id,team_id,owner_agent_id,started_by,title,description,description_format,done_when,reasons,state,dependencies,thread_id,notes,created_at,updated_at,outcome_verdict,outcome_summary,outcome_recorded_at,outcome_recorded_by,tokens_actual_json,source_document_id,completed_at,position,paused,workflow_id,workflow_step_id,review_message_id,archived_at) values
  ('r1',null,'t1','bot','me','Ship 100%_raw\path','alpha desc','html','[null,123,{"id":"","what":"check ok","by":"check","state":"open","how":null,"extra":1},{"id":"b","what":"","by":"check","state":"open","how":null},{"id":"c","what":"no how","by":"review","state":"met"},{"id":"d","what":"bad how","by":"review","state":"failed","how":9},{"id":"e","what":"rev ok","by":"review","state":"met","how":"me"}]','[null,{"id":"d1","kind":"decision","what":"go","state":"made","why":"fast","x":1},{"id":"d2","kind":"decision","what":"bad","state":"open","why":null},{"id":"a1","kind":"assumption","what":"holds","state":"broke","why":null},{"id":"a2","kind":"assumption","what":"bad","state":"made","why":null},{"id":"a3","kind":"assumption","what":"no why","state":"open"}]','accepted','["dep1"]','th_team','note1','2025-01-01','2026-01-01','met','good','2026-01-01','me','{"fast":1}','doc_mine','2026-01-01',1,'hold','wf1','ws1','rm1','2026-01-02'),
  ('r2',null,'t2','bot','other','Other 100XXrawYpath','prefix ship in desc','markdown','not-json','{"not":"array"}','in_progress',null,'th_fac',null,'2025-01-03','2026-01-03',null,null,null,null,null,null,null,0,null,null,null,null,null),
  ('c1','r1','t1','bot','me','Fast ship word',null,'markdown','[{"id":"g","what":"goal needle","by":"check","state":"open","how":"ci"}]','[]','review',null,'th_dm_ok',null,'2025-01-02','2026-01-02',null,null,null,null,null,null,null,0,null,null,null,null,null),
  ('c2','r1','t1','other','me','Spaceship mid',null,'markdown','[]','[]','killed',null,'th_doc_ok',null,'2025-01-04','2026-01-04',null,null,null,null,null,null,null,0,'stopped',null,null,null,null),
  ('v_doc',null,'t1',null,'me','Doc owned',null,'markdown','[]','[]','proposed',null,'th_doc_ok',null,'2025-01-05','2026-01-05',null,null,null,null,null,null,null,2,null,null,null,null,null),
  ('v_task',null,'t1',null,'me','Doc task',null,'markdown','[]','[]','hold',null,'th_doc_task',null,'2025-01-06','2026-01-06',null,null,null,null,null,null,null,3,null,null,null,null,null),
  ('h_doc',null,'t1',null,'me','Doc priv',null,'markdown','[]','[]','accepted',null,'th_doc_no',null,'2025-01-07','2026-01-07',null,null,null,null,null,null,null,4,null,null,null,null,null),
  ('h_del',null,'t1',null,'me','Deleted th',null,'markdown','[]','[]','accepted',null,'th_del',null,'2025-01-08','2026-01-08',null,null,null,null,null,null,null,5,null,null,null,null,null),
  ('h_blk',null,'t1',null,'me','Hidden blk',null,'markdown','[]','[]','blocked',null,'th_dm_no',null,'2025-01-09','2026-01-09',null,null,null,null,null,null,null,6,null,null,null,null,null);
insert into tasks(id,team_id,title,state,thread_id,created_at,updated_at,position)
  select 'bk_'||lpad(i::text,2,'0'),'t_bulk','BulkItem '||i,'proposed','th_dm_ok','2025-02-01','2026-02-01',i from generate_series(1,55)i;"#,
    )
    .await
    .unwrap();
    let app = hyperidle_server::router(
        hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(db))),
        "deployment",
        "1",
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let raw = async |method: &str, headers: &[(&str, &str)], body: &str| {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let mut req = format!("{method} /api/actions/search_tasks HTTP/1.1\r\nHost: localhost\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if !body.is_empty() {
            req.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        req.push_str("Connection: close\r\n\r\n");
        req.push_str(body);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let (head, payload) = out.split_once("\r\n\r\n").unwrap();
        let st: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (st, serde_json::from_str::<Value>(payload).unwrap())
    };
    let jh = |k| [("Content-Type", "application/json"), ("X-API-Key", k)];
    let call = async |v: Value| raw("POST", &jh("person"), &v.to_string()).await;
    let ids = |v: &Value| -> Vec<String> {
        v["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().into())
            .collect()
    };

    // Actual schema projection (30 fields), DoneWhen/reason parsing, and visible needs.
    let (st, full) = call(json!({"ids":["r1","r2"]})).await;
    assert_eq!((st, ids(&full)), (200, vec!["r2".into(), "r1".into()]));
    let (r2, r1) = (&full["data"][0], &full["data"][1]);
    assert_eq!(r1.as_object().unwrap().len(), 30);
    assert!(schema_cols == 0 || schema_cols as usize + 1 == 30);
    let dw = json!([{"id":"","what":"check ok","by":"check","state":"open","how":null},{"id":"e","what":"rev ok","by":"review","state":"met","how":"me"}]);
    let rs = json!([{"id":"d1","kind":"decision","what":"go","state":"made","why":"fast"},{"id":"a1","kind":"assumption","what":"holds","state":"broke","why":null}]);
    assert_eq!((&r1["doneWhen"], &r1["reasons"]), (&dw, &rs));
    assert_eq!(r1["position"], 1);
    assert_eq!(r1["paused"], "hold");
    assert_eq!(r1["archivedAt"], "2026-01-02");
    assert_eq!(r1["reviewMessageId"], "rm1");
    assert_eq!((&r2["doneWhen"], &r2["reasons"]), (&json!([]), &json!([])));
    let vis_ids = [
        "r1", "r2", "c1", "c2", "v_doc", "v_task", "h_doc", "h_del", "h_blk",
    ];
    let vis = call(json!({"ids": vis_ids})).await.1;
    let rows = vis["data"].as_array().unwrap();
    let got_needs: Vec<_> = vis_ids
        .into_iter()
        .map(|id| rows.iter().find(|r| r["id"] == id).unwrap()["need"].clone())
        .collect();
    assert_eq!(
        json!(got_needs),
        json!([
            "input", "review", null, null, "input", "review", null, null, "stuck"
        ])
    );

    // Filters: null/id parent, AND, ids precedence, wildcards % _ \, ranking, excludeKilled, excludeIds gap, limits.
    for (q, want) in [
        (
            r#"{"parentTaskId":null,"teamId":"t1","limit":101}"#,
            "r1,v_doc,v_task,h_doc,h_del,h_blk",
        ),
        (r#"{"parentTaskId":"r1"}"#, "c1,c2"),
        (
            r#"{"ownerAgentId":"bot","startedBy":"me","state":"review","threadId":"th_dm_ok"}"#,
            "c1",
        ),
        (r#"{"parentTaskId":"r1","limit":1,"excludeIds":["c1"]}"#, ""),
        (r#"{"ids":[]}"#, ""),
        (
            r#"{"ids":["r1","r2"],"threadId":"th_team","text":"nope","limit":1}"#,
            "r1",
        ),
        (r#"{"text":"%_raw\\"}"#, "r1"),
        (r#"{"text":"goal needle"}"#, "c1"),
        (
            r#"{"text":"ship","teamId":"t1","limit":101}"#,
            "r1,c1,c2,r2",
        ),
        (r#"{"text":"ship","excludeKilled":true}"#, "r1,c1,r2"),
        (r#"{"text":"ship","threadId":"th_fac"}"#, "r2"),
        (r#"{"text":"ship","limit":2,"excludeIds":["r1"]}"#, "c1"),
    ] {
        let out = raw("POST", &jh("person"), q).await.1;
        assert_eq!(ids(&out).join(","), want, "{q}");
    }
    assert_eq!(ids(&call(json!({"teamId":"t_bulk"})).await.1).len(), 55);
    assert_eq!(ids(&call(json!({"text":"BulkItem"})).await.1).len(), 50);

    // HTTP/auth/validation/native parity and DB loss.
    let utf8 = [
        ("Content-Type", "application/json; charset=utf-8"),
        ("X-API-Key", "person"),
    ];
    let p_only = [("X-API-Key", "person")];
    let no_key = [("Content-Type", "application/json")];
    let max_ok = r#"{"limit":9007199254740991,"startedBy":"me"}"#;
    assert_eq!(raw("POST", &jh("person"), max_ok).await.0, 200);
    assert_eq!(raw("POST", &p_only, "").await.0, 200);
    assert_eq!(raw("POST", &utf8, "{}").await.0, 200);
    assert_eq!(raw("GET", &p_only, "").await.0, 404);
    assert_eq!(raw("POST", &no_key, "{}").await.0, 401);
    let (st, nobody) = raw("POST", &[("X-API-Key", "deployment")], "").await;
    assert_eq!(st, 403);
    assert_eq!(nobody["problems"][0]["code"], "no_person");
    assert_eq!(
        raw("POST", &jh("deployment"), r#"{"limit":0}"#).await.0,
        400
    );
    assert_eq!(raw("POST", &jh("person"), "{bad").await.0, 500);
    for (body, code, field) in [
        ("[]", "invalid_type", None),
        (
            r#"{"parentTaskId":123}"#,
            "invalid_type",
            Some("parentTaskId"),
        ),
        (
            r#"{"ownerAgentId":null}"#,
            "invalid_type",
            Some("ownerAgentId"),
        ),
        (r#"{"excludeIds":"r1"}"#, "invalid_type", Some("excludeIds")),
        (r#"{"state":null}"#, "invalid_value", Some("state")),
        (r#"{"limit":1.5}"#, "invalid_type", Some("limit")),
        (r#"{"limit":-1}"#, "too_small", Some("limit")),
        (r#"{"limit":9007199254740992}"#, "too_big", Some("limit")),
        (r#"{"extra":true}"#, "unrecognized_keys", None),
    ] {
        let (st, err) = raw("POST", &jh("person"), body).await;
        let issue = &err["details"]["issues"][0];
        let want_path: Vec<&str> = field.into_iter().collect();
        assert_eq!((st, err["code"].as_str()), (400, Some("VALIDATION_ERROR")));
        assert_eq!(
            (issue["code"].as_str(), &issue["path"]),
            (Some(code), &json!(want_path))
        );
    }
    let frac = raw("POST", &jh("person"), r#"{"limit":1.5}"#).await.1;
    assert_eq!(frac["details"]["issues"][0]["format"], "safeint");

    driver.abort();
    let _ = driver.await;
    let err = call(json!({})).await;
    assert_eq!(
        err,
        (
            500,
            json!({"error":"Internal server error","code":"INTERNAL_ERROR"})
        )
    );
    server.abort();
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn open_task_hierarchy_attachments_visibility_tokens_cycles_and_contract() {
    let pg = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let (db, driver) = tokio_postgres::connect(&pg, tokio_postgres::NoTls)
        .await
        .unwrap();
    let driver = tokio::spawn(driver);
    db.batch_execute(
        r#"set search_path=pg_temp;
create temp table users(id text,key_hash text,owner_user_id text,run boolean default false,status text default 'active');
insert into users values('me',encode(sha256('person'),'hex'),null);
create temp table documents(id text,parent_kind text,parent_id text,position integer,title text,scope_kind text,scope_id text,slot text);
create temp table threads(id text,host_kind text,host_id text,participants text,deleted_at text);
insert into threads values
  ('th_q','team','t1','[]',null),
  ('th_r','team','t1','[]',null),
  ('th_priv','user','other','["other"]',null),
  ('th_plain','team','t1','[]',null);
create temp table messages(thread_id text,type text,resolved_at text);
insert into messages values
  ('th_q','questionnaire',null),
  ('th_r','review',null),
  ('th_priv','questionnaire',null);
create temp table tasks(id text primary key,team_id text not null,owner_agent_id text,title text not null,description text,state text not null,dependencies text,thread_id text not null,notes text,created_at text not null,updated_at text not null,outcome_verdict text,outcome_recorded_at text,outcome_recorded_by text,parent_task_id text,tokens_actual_json text,source_document_id text,completed_at text,outcome_summary text,position integer not null default 0,done_when text not null default '[]',reasons text not null default '[]',paused text,started_by text,description_format text not null default 'markdown',workflow_id text,review_message_id text,archived_at text,workflow_step_id text);
insert into tasks(id,parent_task_id,team_id,title,state,thread_id,created_at,updated_at,position,done_when,reasons,tokens_actual_json) values
  ('gp',null,'t1','Grandparent','in_progress','th_r','2025-01-01','2026-01-01',0,'[]','[]','{"byTier":{"hi":{"in":999}}}'),
  ('p','gp','t1','Parent','in_progress','th_priv','2025-01-02','2026-01-02',0,'[]','[]','{"byTier":{"hi":{"in":500}}}'),
  ('root','p','t1','Root','in_progress','th_q','2025-01-03','2026-01-03',1,'[{"id":"d1","what":"ok","by":"check","state":"open","how":null}]','[{"id":"r1","kind":"decision","what":"go","state":"made","why":"fast"}]','{"byTier":{"lo":{"in":2}}}'),
  ('c_b','root','t1','Child B','in_progress','th_r','2025-01-04','2026-01-04',1,'[]','[]','{"byTier":{"lo":{"in":1.5}}}'),
  ('c_a','root','t1','Child A','in_progress','th_priv','2025-01-04','2026-01-04',1,'[]','[]','{"byTier":{"lo":{"in":2}}}'),
  ('c_early','root','t1','Child Early','blocked','th_priv','2025-01-03','2026-01-04',1,'[]','[]',null),
  ('c_pos0','root','t1','Child Pos0','in_progress','th_plain','2025-01-09','2026-01-04',0,'[]','[]','{"byTier":{"lo":{"in":0}}}'),
  ('gc_q','c_b','t1','Grandchild Q','in_progress','th_q','2025-01-05','2026-01-05',0,'[]','[]',null),
  ('zero',null,'t1','Zero','proposed','th_plain','2025-01-01','2026-01-01',0,'[]','[]','{"byTier":{"lo":{"in":0}}}'),
  ('empty',null,'t1','Empty','proposed','th_plain','2025-01-01','2026-01-01',0,'[]','[]','{"in":42}');
insert into tasks(id,parent_task_id,team_id,title,state,thread_id,created_at,updated_at,position,tokens_actual_json)
  select 'd_'||lpad(i::text,2,'0'), case when i=0 then null else 'd_'||lpad((i-1)::text,2,'0') end, 't1', 'Depth '||i, 'in_progress', 'th_q', '2025-01-01', '2026-01-01', 0, '{"byTier":{"lo":{"in":1}}}'
  from generate_series(0,33) i;
insert into tasks(id,parent_task_id,team_id,title,state,thread_id,created_at,updated_at,position,tokens_actual_json) values
  ('cyc_self','cyc_self','t1','Self','in_progress','th_plain','2025-01-01','2026-01-01',0,'{"byTier":{"lo":{"in":7}}}'),
  ('cyc_a','cyc_b','t1','Cyc A','in_progress','th_r','2025-01-01','2026-01-01',0,'{"byTier":{"lo":{"in":3}}}'),
  ('cyc_b','cyc_a','t1','Cyc B','in_progress','th_q','2025-01-01','2026-01-01',0,'{"byTier":{"lo":{"in":4}}}'),
  ('cyc_leaf','cyc_a','t1','Cyc Leaf','in_progress','th_plain','2025-01-01','2026-01-01',0,'{"byTier":{"lo":{"in":2}}}');
insert into documents(id,parent_kind,parent_id,position,title,scope_kind,scope_id,slot) values
  ('att_priv','task','root',0,'A','user','other','ordinary'),
  ('att_b','task','root',1,'B','team','t1','ordinary'),
  ('att_a','task','root',1,'A','team','t1','ordinary'),
  ('att_thread','thread','root',0,'Ignored','team','t1','ordinary'),
  ('att_doc','document','root',0,'Ignored','team','t1','ordinary'),
  ('att_null',null,'root',0,'Ignored','team','t1','ordinary');
insert into documents(id,parent_kind,parent_id,position,title,scope_kind,scope_id,slot)
  select 'many_'||lpad(i::text,3,'0'),'task','empty',i,'Doc '||i,'team','t1','ordinary'
  from generate_series(1,205) i;"#,
    )
    .await
    .unwrap();
    let app = hyperidle_server::router(
        hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(db))),
        "deployment",
        "1",
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let raw = async |method: &str, headers: &[(&str, &str)], body: &str| {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let mut req = format!("{method} /api/actions/open_task HTTP/1.1\r\nHost: localhost\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if !body.is_empty() {
            req.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        req.push_str("Connection: close\r\n\r\n");
        req.push_str(body);
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let (head, payload) = out.split_once("\r\n\r\n").unwrap();
        let st: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (st, serde_json::from_str::<Value>(payload).unwrap())
    };
    let jh = |k| [("Content-Type", "application/json"), ("X-API-Key", k)];
    let open = async |id: &str| raw("POST", &jh("person"), &json!({"id":id}).to_string()).await;

    // Shape, field types, visibility on ancestors/subtree, sibling order, attachments, fractional tokens.
    let (st, res) = open("root").await;
    assert_eq!(st, 200, "{res}");
    let d = &res["data"];
    assert_eq!(d.as_object().unwrap().len(), 7);
    assert!(d.get("sessions").is_none());
    assert_eq!(d["threadId"], "th_q");
    assert_eq!(d["task"].as_object().unwrap().len(), 30);
    assert_eq!(d["task"]["need"], "input");
    assert_eq!(d["task"]["position"], 1);
    assert_eq!(
        d["task"]["doneWhen"],
        json!([{"id":"d1","what":"ok","by":"check","state":"open","how":null}])
    );
    assert_eq!(
        d["task"]["reasons"],
        json!([{"id":"r1","kind":"decision","what":"go","state":"made","why":"fast"}])
    );
    let ancestors = d["ancestors"].as_array().unwrap();
    assert_eq!(
        ancestors
            .iter()
            .map(|a| (&a["id"], &a["need"]))
            .collect::<Vec<_>>(),
        vec![
            (&json!("gp"), &json!("review")),
            (&json!("p"), &Value::Null)
        ]
    );
    assert_eq!(ancestors[0].as_object().unwrap().len(), 30);
    let children = d["children"].as_array().unwrap();
    assert_eq!(
        children
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["c_pos0", "c_early", "c_a", "c_b"]
    );
    assert_eq!(children[0].as_object().unwrap().len(), 32);
    assert_eq!(children[1]["need"], "stuck");
    assert_eq!(children[2]["need"], Value::Null);
    assert_eq!(children[3]["need"], "review");
    assert_eq!(children[3]["openBelow"], json!({"input":1,"review":0}));
    assert_eq!(children[3]["children"][0]["id"], "gc_q");
    assert_eq!(d["openBelow"], json!({"input":1,"review":1}));
    assert_eq!(d["tokensActualRollup"], json!(5.5));
    assert_eq!(d["attachments"], json!(["att_priv", "att_a", "att_b"]));

    // Zero vs null tokens, and 200 attachment cap.
    assert_eq!(open("zero").await.1["data"]["tokensActualRollup"], json!(0));
    let empty = open("empty").await.1["data"].clone();
    assert_eq!(empty["tokensActualRollup"], Value::Null);
    let many = empty["attachments"].as_array().unwrap();
    assert_eq!(many.len(), 200);
    assert_eq!(
        (&many[0], &many[199]),
        (&json!("many_001"), &json!("many_200"))
    );

    // Bounded depth: 32 edges downward and 32 ancestors upward.
    let top = open("d_00").await.1["data"].clone();
    assert_eq!(top["openBelow"], json!({"input":32,"review":0}));
    assert_eq!(top["tokensActualRollup"], json!(33));
    let bottom = open("d_33").await.1["data"].clone();
    let bot_anc = bottom["ancestors"].as_array().unwrap();
    assert_eq!(bot_anc.len(), 32);
    assert_eq!(
        (&bot_anc[0]["id"], &bot_anc[31]["id"]),
        (&json!("d_01"), &json!("d_32"))
    );

    // Cycles: self-loop, 2-cycle through root, cycle above root.
    let self_view = open("cyc_self").await.1["data"].clone();
    assert_eq!(self_view["ancestors"], json!([]));
    assert_eq!(self_view["children"], json!([]));
    assert_eq!(self_view["tokensActualRollup"], json!(7));
    let two_view = open("cyc_a").await.1["data"].clone();
    assert_eq!(two_view["ancestors"].as_array().unwrap().len(), 1);
    assert_eq!(two_view["ancestors"][0]["id"], "cyc_b");
    assert_eq!(two_view["children"][0]["id"], "cyc_b");
    assert_eq!(two_view["children"][0]["children"], json!([]));
    assert_eq!(two_view["tokensActualRollup"], json!(9));
    let leaf_view = open("cyc_leaf").await.1["data"].clone();
    assert_eq!(
        leaf_view["ancestors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["cyc_b", "cyc_a"]
    );
    assert_eq!(leaf_view["children"], json!([]));
    assert_eq!(leaf_view["tokensActualRollup"], json!(2));

    // HTTP contract: 422 problem shape, auth, deployment no_person vs validation order, 404, 500.
    assert_eq!(
        open("missing").await,
        (
            422,
            json!({"ok":false,"problems":[{"code":"not_found","message":"Task missing not found"}]})
        )
    );
    let utf8 = [
        ("Content-Type", "application/json; charset=utf-8"),
        ("X-API-Key", "person"),
    ];
    assert_eq!(raw("POST", &utf8, r#"{"id":"zero"}"#).await.0, 200);
    assert_eq!(raw("GET", &[("X-API-Key", "person")], "").await.0, 404);
    assert_eq!(
        raw(
            "POST",
            &[("Content-Type", "application/json")],
            r#"{"id":"zero"}"#
        )
        .await
        .0,
        401
    );
    let (st, nobody) = raw("POST", &jh("deployment"), r#"{"id":"zero"}"#).await;
    assert_eq!(
        (st, nobody["problems"][0]["code"].as_str()),
        (403, Some("no_person"))
    );
    assert_eq!(raw("POST", &jh("deployment"), "{}").await.0, 400);
    assert_eq!(raw("POST", &[("X-API-Key", "person")], "").await.0, 400);
    assert_eq!(raw("POST", &jh("person"), "{bad").await.0, 500);
    for (body, code, field) in [
        ("[]", "invalid_type", None),
        ("{}", "invalid_type", Some("id")),
        (r#"{"id":123}"#, "invalid_type", Some("id")),
        (r#"{"id":"zero","extra":true}"#, "unrecognized_keys", None),
    ] {
        let (st, err) = raw("POST", &jh("person"), body).await;
        let issue = &err["details"]["issues"][0];
        let want_path: Vec<&str> = field.into_iter().collect();
        assert_eq!((st, err["code"].as_str()), (400, Some("VALIDATION_ERROR")));
        assert_eq!(
            (issue["code"].as_str(), &issue["path"]),
            (Some(code), &json!(want_path))
        );
    }

    driver.abort();
    let _ = driver.await;
    assert_eq!(
        open("zero").await,
        (
            500,
            json!({"error":"Internal server error","code":"INTERNAL_ERROR"})
        )
    );
    server.abort();
}
