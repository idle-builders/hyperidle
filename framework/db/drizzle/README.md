# PostgreSQL migrations

Write a new SQL file and append its matching entry to `meta/_journal.json`. Keep the existing entries in order and never edit applied SQL. The Rust storage crate compares the installed history with this journal before applying new changes.

The local host initializes both the workspace and runner stores. For a shared workspace, run the server's explicit schema migration command from the [shared backend guide](../../../docs/deployment/shared-backend.md).

Test an empty database, repeat startup, and rollback with a disposable PostgreSQL 18 instance. See the [testing guide](../../../docs/guides/developer/testing.md).
