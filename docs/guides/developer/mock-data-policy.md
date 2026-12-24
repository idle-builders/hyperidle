# Disposable data

Start each test with an empty profile. Keep generated names, messages, documents and credentials in the test fixture. Never put sample records in the default workspace.

Use the real PostgreSQL tests for access checks, transaction rollback and restart behavior. Use local scripted replies for timeouts, dropped connections and stale requests. Stop the disposable host before deleting its profile.
