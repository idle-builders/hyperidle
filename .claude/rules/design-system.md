# Design System

The UI lives in `applications/native/src/`: Rust drawn with Rune, no component library. Shared parts are in `design/`. Design decisions live in `plans/design-restart/` (`information-architecture.md`, `journey-map.md`, `cutover-plan.md`); the studio on branch `design/studio-recovery` is the visual reference.

## Token contract

- **Source of truth:** `applications/native/src/design/tokens.rs`. A test compares the theme with `tokens.tsv` beside it.
- `cargo test --locked -p hyperidle-native --test design_values` checks colours, text styles, spacing, radii, line widths, shadows and blur. The compiler catches unknown names.
- Skin: Paper only. Two modes: light and dark.

## Adding UI

- Use tokens and the shared parts in `design/`. Keep raw colours and sizes in `tokens.rs`. Inside a design part, a number copied from the old CSS needs the rule name on that line.
- No made-up data in production code. Screens read the backend; tests hold their own stories.
