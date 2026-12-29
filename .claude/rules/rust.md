---
paths:
  - "**/*.rs"
---

# Rust

## Enforced — a tool stops you

- **Types must be clean.** `cargo check --locked --workspace --all-targets` has no errors and no
  warnings.
- **Format.** `cargo fmt --all --check`.
- **Dependencies.** Import another crate through its public API, never by relative path.

## Convention — nothing checks these, so they are on you

- Raw SQL migrations only in `framework/*/drizzle/`; never change the database shape anywhere else.
- Scope updates and deletes with a WHERE clause. Log through `hyperidle_domain::log`.
- Use snake_case for functions and variables, PascalCase for types and SCREAMING_SNAKE_CASE for constants.
- Name a module for its main export. Keep re-export lists at the crate root.
- Result types for expected errors. Let unexpected errors propagate — no swallowing.
- Run `ls applications/ crates/ framework/ tools/` for the live package set. Never work from a
  remembered list, and never hardcode a package path in a script, guard or config — discover by
  scanning, and hard-fail when the scan finds nothing.

## No fabricated content in production code

Not as a fallback, not as a placeholder, not as a convenience. A shipping code path may never invent a
value it does not have — no hardcoded sample rows served from a route, no
`if (!isValid(payload)) return SAMPLE` substitution, no invented names, amounts or vendors standing in
for real ones. **Prefilling a database with demo rows is fine** — that is data, and belongs in a seed. The line is code versus data: seed rows freely, fabricate in code never. When a real
value is missing, say so in the interface — an honest empty state, an explicit "no preview available",
a fallback that renders nothing invented. A fabricated fallback is worse than a blank one, because to
the person reading it, it is indistinguishable from the truth.

## Verify framework APIs against source

When using Rune, axum, tokio-postgres or another library's API, check the pattern against that project's
own current docs rather than recalling it. Flag anything you could not verify with `⚠️ UNVERIFIED` and
cite the doc URL for non-obvious usage.
