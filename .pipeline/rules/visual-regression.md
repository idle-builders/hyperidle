# Visual evaluation

Read by `/design` and `/review`. Slot: `visual`.

**Judge the running application.** Not the source, not a component in isolation, not a lint result.
Drive the real app, get it into the real state, and look at it.

The Rust screen is the single design source of truth; shared parts are in
`applications/native/src/design/` and are drawn together by `hyperidle-native --gallery`.

## 1. Drive the app

Build and open the development app (`tools/app-mac/README.md`). The browser tools cannot drive it;
use computer-use.

Reach the state that matters — the page the user lands on, real seeded data, the interaction under
change. A surface judged on its empty state has not been judged.

## 2. Look at the pixels

Take the screenshot and read it. Reading code is not a visual check, and neither is a green build.

## 3. Compare, numerically when it helps

When there is something to compare against — before vs after, the same surface in the other theme or
at another window size — capture both and compare them. Use it to answer "did anything else move" —
it is a measurement you take, not a verdict on taste.

## 4. Where the images go

The scratchpad. **No image enters the repo, a commit, a pull request or main** — the finding travels as
words and numbers. And no image comparison gets wired into `verify` or CI: committed reference frames
were tried once and reverted, because they are binary churn, 1px-fragile across platforms, and drag
Docker into a gate that must run locally.

## 5. Founder review of the live render

The primary gate for anything visually novel or high-exposure, and it belongs in the plan as a hard
stop. The founder annotates the render; the screen is revised until approved. Never auto-approve
because a tool would not start, and never offer a passing build in its place.

## Non-negotiable

- Never call a UI change done without having looked at the running app.
