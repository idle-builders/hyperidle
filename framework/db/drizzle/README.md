# PostgreSQL migrations

Write a new SQL file and append its matching entry to `meta/_journal.json`. Keep the existing entries in order and never edit applied SQL. The Rust storage crate compares the installed history with this journal before applying new changes.

## `"adds": true`

Server copies are replaced one by one, so the old ones work on beside a new migration. Put `"adds": true` in a journal entry only if an older server that goes on reading and writing would not notice it, such as a new table, index, or column that is nullable or has a default. A new `NOT NULL` column without a default does not qualify, and neither does anything that removes, renames or narrows. Without the mark the migration refuses to run until every server of the workspace has stopped.

The local host initializes both the workspace and runner stores. For a shared workspace, run the server's explicit schema migration command from the [shared backend guide](../../../docs/deployment/shared-backend.md).

Test an empty database, repeat startup, and rollback with a disposable PostgreSQL 18 instance. See the [testing guide](../../../docs/guides/developer/testing.md).
