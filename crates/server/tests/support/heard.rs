//! Inboxes that hear the database, as the server's does.
use hyperidle_server::Inbox;
use std::sync::Arc;
use tokio::sync::RwLock;

/// An inbox that writes on `db` and, as the server's does, hears what is announced in the
/// schema that connection is in.
pub async fn inbox(db: Arc<RwLock<hyperidle_pg::Client>>, url: &str) -> Inbox {
    let writes = db
        .read()
        .await
        .query_one(
            "SELECT current_database()::text, current_schema()::text",
            &[],
        )
        .await
        .unwrap();
    let (database, schema): (String, String) = (writes.get(0), writes.get(1));
    let mut config = url.parse::<hyperidle_pg::Config>().unwrap();
    config.dbname(&database);
    let (listening, connection, heard) = config.connect_listening().await.unwrap();
    tokio::spawn(connection);
    listening
        .execute("SELECT set_config('search_path',$1,false)", &[&schema])
        .await
        .unwrap();
    let inbox = Inbox::new(db);
    tokio::spawn(inbox.listening(listening, heard).await.unwrap());
    inbox
}

/// What a change to `topic` announces, committed on `db`.
#[allow(dead_code)]
pub async fn announce(db: &hyperidle_pg::Client, topic: &str) {
    db.execute(
        "SELECT pg_notify('hyperidle_' || quote_ident(current_schema())::regnamespace::oid,
                          json_build_array($1::text, NULL, 0)::text)",
        &[&topic],
    )
    .await
    .unwrap();
}
