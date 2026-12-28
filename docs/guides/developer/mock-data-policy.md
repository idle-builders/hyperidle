# Disposable data

Production code holds no made-up data: screens and the server show only what is stored, and say so when a value is missing. Never use the name `Nimmly`, a real product; `Northwind` is the made-up company.

Start each test with an empty profile. Keep generated names, messages, documents and credentials in the test fixture. Never put sample records in the default workspace.

Use the real PostgreSQL tests for access checks, transaction rollback and restart behavior. Use local scripted replies for timeouts, dropped connections and stale requests. Stop the disposable host before deleting its profile.
