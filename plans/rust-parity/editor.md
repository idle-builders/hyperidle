# Editing documents in place (T-qra4ep, T-5pf74p)

## State

The surface is mounted on the document page (`applications/native/src/writing.rs` and
`knowledge.rs`), replacing `body_field.rs`. `applications/native/src/field.rs` owns the editing
surface, `crates/editor` holds the model, Markdown load/save, editing rules and undo, and
`design/doc.rs` draws the same blocks for reading and writing.

Use: `Field::default()`, `set_text(&str)`, `markdown() -> String` (written at each call, only on
save/leave — never per keypress or frame), `focus(&mut Tx)`, `view(&field, find, changed)`.
`changed` hears text changes, not caret moves. `main.rs` wires `on_ime` and the blink/drag tick.

```
cargo test -p hyperidle-native -- field::
cargo test -p hyperidle-native -- writing_tests::tools
node tools/parity/record-editor.mjs <old checkout>   # re-records the "bar:", "menu:", "beside:" and "text:" cases of steps.json
node tools/parity/record-paste.mjs <old checkout>    # re-records paste.json (paste, copy, cut)
cargo test -p hyperidle-editor --test paste           # PASTE_CASES=<file> runs another recording
cargo test -p hyperidle-native -- a_key_press_in --ignored --nocapture
cargo test -p hyperidle-native -- real_page_speed_in_long_document_and_large_table --ignored --nocapture
node tools/parity/random-editor.mjs <old checkout> <out dir> <seed> <count> [--shrink]   # random sessions, old against native
```

The format bar, the link box and the line under the text are in `writing.rs`; which button shows
pressed is `crates/editor/src/active.rs` (TipTap's `isActive`). The old editor configures no
placeholder, so an empty document or line shows no words of its own (seen in the running old app).

Keys are the Mac's in the old window: Home/End/Page scroll the page (with Shift they select, with
Shift or Option pages take the caret), Option+Up/Down by paragraph, the Control keys, and TipTap's
shortcuts. Control+K stays the app's Find, as before.

## Paste, copy and cut (T-qgkrpe)

A port of what the old editor did, over a node tree of its own (`crates/editor/src/tree.rs`):
ProseMirror's replace and fitting (`transform.rs`), an HTML reader (`dom.rs`), ProseMirror's HTML
parser and writer (`html.rs`), linkifyjs' address finder (`links.rs`) and the paste handlers, paste
rules and clipboard shape (`paste.rs`). Native wiring is in `field.rs` (⌘C, ⌘X, ⌘V, and Paste and
Match Style as ⇧⌘V or ⌥⇧⌘V) and `design/doc.rs` (`copies`, for a text that is only read). Copy puts
plain text and HTML. VS Code's language is read from Chromium's clipboard data. HTML is read as the
other app wrote it: only words and shape are taken, nothing is fetched.

Against the real old editor in Chromium:

- `tests/data/paste.json`: 960 of 960 cases.
- Random links (7,000 plain-text pastes): all the same.
- Random copy and cut (about 740): all the same.
- Random broken-up HTML (nesting of junk no program writes): 94 to 97 % the same. Two thirds of
  the rest differ only in where the caret lands after pasting a table with merged cells (which
  saves as `[table]` in both).
- 5 MB pastes: in release, about 23 ms for plain text and 389 ms for repeated short HTML paragraphs (817–899 ms and 2,048 ms in Chromium). These timings exclude native painting.

Not the same: a table with merged cells is not padded to the width of its spans; a few rare mixes
of marks, spaces and addresses are written differently.

## Screen readers and input methods

- **Screen readers (T-7548a6)** get one unseen `MultilineTextInput` in the region “The document's
  text” while an assistive program runs. It keeps its identity through edits and composition.
  `field/assist.rs` measures clear carets on the drawn text and sends their positions through
  `El::text_geometry`. The field is busy until the next layout supplies the new boxes. Only the
  current layout is kept. Offscreen blocks have estimated positions.
  Rune reports separate lists, tables, checkboxes and rules alongside the editable text.
  Chromium includes checkbox labels and extra breaks in the value. Joined emoji and combining
  accents can have zero-width boxes for individual characters, and mixed right-to-left text
  can have negative widths. Past 64 KiB Rune uses its own layout and drops headings. The `/` and `@` rows
  report selected, as the old ones. Checked in Rune's tree and updates.
  The Mac denied a test client access, so VoiceOver still needs a hand check.
- **Input methods:** Marked text is underlined, stays out of the document until committed, works
  in formatted text and tables, and places the candidate window at the caret.

## Speed and memory

Debug build, a key press with its frame (no graphics card):

| Document | Bare field (median / worst) | Real page (open / median / worst) |
|---|---|---|
| 5,004 lines, 3,893 blocks | 2.8 to 3.1 ms / 6.6 ms | 266 ms / 4.4 ms / 23.4 ms |
| 200-row table | 5.8 to 5.9 ms / 6.9 ms | 21 ms / 6.5 ms / 10.2 ms |

Only the pieces near the window are built (`virtual_rows`); building all of them took 28 ms. A
table is one piece. Rune reuses unchanged rows while writing. Undo stores only the changed block slice.

## Pick: our own surface

| Way | Verdict |
|---|---|
| One Rune rich `text_input` | Lost. No tables, no checklists, no lists inside quotes. |
| One Rune `text_input` per block | Lost. Splits selection, drag, and undo across blocks. |
| **Own surface** | Picked. One model, one selection, one undo. |

Rune gives: styled `text`, highlights/underlines, point↔offset hit-testing, IME, key routing,
clipboard, drag auto-scroll, virtual lists, and accessibility hooks. We own: model, Markdown,
editing rules, undo, caret moves, click selection, and table layout.

## Parity with the old editor (TipTap + tiptap-markdown)

Tested against the real old editor in Chromium:

- **Load + save:** 111 of 111 repo `.md` files (`docs/` and `plans/`) match byte-for-byte on both
  passes; 70 of 71 regression cases in `tests/data/docs.json` match (remaining 1: empty list item
  + blank line ends a list in `markdown-it` but continues in `pulldown-cmark`). Across 2,200
  random torture docs: 93.8% exact on first save, 97.5% on second; rare leftovers are `~~~~`
  strikethrough/flanking edge cases, 1-column table vs setext H2, autolink at end of paragraph,
  and 4 cases where the old JS `shiftDelim` splits surrogate pairs (`🇺🇸`).
- **Editing:** all cases in `tests/data/steps.json` match but the two named in `DIFFERENT`
  (undo past your own edits empties the doc in old TipTap, ours stops; Quote over two table cells,
  which the old editor holds as a selection of cells). The cases named `bar: …` were recorded by pressing the bar, the
  link box and the line in the running old app, with which button then showed pressed. Across 1,050 generated multi-step sessions
  (5,136 steps): 835/1,050 exact Markdown; leftovers were ProseMirror `CellSelection` / cross-cell Delete (ported since, 14.11; these sessions
  were not made again), 500 ms paste+Enter undo grouping, and nested
  blocks in table cells. Select-all + Delete/Backspace/Cut/Type now leaves a plain empty paragraph,
  matching old TipTap; Select-all + Enter is a no-op.
- **No panics:** 3×60 s fuzzing (1.20M random byte docs, 1.24M random positions, 750k random edit
  sessions / 22.5M steps) passed with zero panics.

Copied old quirks kept on purpose: images dropped on save, bare `|` in table cells, Enter in a
table cell saves `[table]`, HTML saved as `&lt;…&gt;`, soft breaks after marks dropped, mixed
`- [ ]` lists get an empty task item, `__init__` becomes bold.

## Rules, tables, the caret between them, Control+T and Control+Y (T-zm2pmz)

A selection is in words, on a whole piece (`Hold::Node`: a rule by click, any line by ⌘click) or
in the room between two pieces (`Hold::Gap`, ProseMirror's gap cursor): `beside.rs`. As in the
old window a picked piece looks as it did; the caret between pieces is a short black line.
Control+T swaps the letters around the caret. Control+Y puts back what ⌥⌫, ⌥⌦ and ⌘⌫ took
(Blink's kill ring); Control+K, +W and +U kill nothing there.

- `steps.json`: 1,247 `beside:` and 240 `cells:` cases from the running old editor, run by the
  model (`tests/edit.rs`; presses that depend on where things are drawn, drags and `cells:` cases
  are left to the window) and, for every case with the mouse, by the window (`field_tests.rs`).
- A drag beside a rule or table ends where Chrome puts it. A picked rule is dragged to another
  place, with the old drop line (`move_rule`).
- Cells are picked as prosemirror-tables picks them: a drag or ⇧click across cells, three presses,
  ⇧arrows at a cell's edge. Typing, deleting, formats, copy, cut and paste act on the cells. As in
  the old editor nothing shows which are picked (`cells.rs`).
- Random sessions (492 of 700 generated, the others named a missing piece): 426 match
  after focusing the old editor with a click. Of the 66 that differ, 15 start to differ
  at a press near a rule or table, 22 at an arrow, 20 at a delete or line boundary,
  5 at Control+T or Control+Y and 4 at a format command.

## Ordinary edits (T-bz9xg2)

Return, Backspace, Delete, Tab, the format commands and the Markdown shortcuts are ProseMirror's and
TipTap's own commands on their document tree (`crates/editor/src/{commands,structure}.rs`). Addresses
are linked after every change, as TipTap's autolink does. Undo steps group as ProseMirror's history
does: within half a second and touching the last change (`history.rs`). Words end where the Mac's
end, and ⌘⇧ and an arrow move one end of a selection as Chrome on the Mac does.

Typing over a selection keeps the marks of its first letter. A paragraph break has none.
A mark picked for typing is forgotten by the next key that is not typing. ⇧⌘B is bold where no quote can be.

Tab with nothing to indent leaves the words for the page's next stop. That is first a task's box, if
the document has one, then the comment cards, then the line under the text. A box below what is built
is scrolled to first. From beside a table (a gap or a picked rule) Tab leaves the text. Back from
another field, typing starts at the start of the text. On a box the editor's own keys still work (⌘Z,
⌘B, Return), arrows do nothing, letters do nothing unless the
selection runs over more than one line, and Space ticks it and goes back to the words. ⌘Z from
elsewhere on the page reaches the text once it was typed in.

### Words that vanish, double or move (T-epthaf)

`tools/parity/random-editor.mjs` makes sessions from a seed, records them in the old editor, runs
them in the native window and sorts every one that differs: WORDS (the letters and digits of the
saved text, after the last step or after any one ⌘Z or ⇧⌘Z, are not the same in the same order),
then MARKS or blocks, then undo DEPTH, then SELECTION. A session counts once, under the first that
applies, so a difference in Markdown is never hidden by one in selection. `--shrink` cuts each WORDS
case to its shortest steps. PARTED is a session whose next step names a place native no longer has.
Recordings are not kept: the seed and count make the same sessions again. Sets A, B, C and the
review set came from an earlier generator, so their sessions are not remade by these seeds.

| Sessions | Same before → now | WORDS or PARTED before → now | MARKS | DEPTH | SELECTION |
|---|---|---|---|---|---|
| A (1,765) | 1,649 → 1,678 (95.1%) | 27 → 13 | 32 | 36 | 6 |
| B (1,767) | 1,624 → 1,670 (94.5%) | 30 → 8 | 39 | 42 | 8 |
| C (2,352) | 2,180 → 2,220 (94.4%) | 45 → 29 | 54 | 39 | 10 |
| Review (917312, 332 of 340) | 308 → 311 (93.7%) | 3 → 0 | 10 | 9 | 2 |
| D (602214, 1,943 of 2,000) | looked at only at the end: 1,843 (94.9%) | 14 | 56 | 24 | 6 |

Fewer sessions are "same" than the older counting said, because it now compares every ⌘Z and the
undo depth. Before review, 64 of 8,159 sessions differed in words or parted. In
many of them native keeps words the old editor drops. What they are:

| Cause | A, B, C, D | Shortest case (old → native) | Why it stays |
|---|---|---|---|
| Keys while a task's box has focus, after Tab | 4, 1, 10, 4 (before T-hrxrme) | `- [ ] a` / empty line, Tab, ⌘A, type `more` → `m` / `m` | Copied since T-hrxrme: the box keeps the keys or loses them, as the old one. The sessions were not run again |
| Where ↑ or ↓ (also with ⇧ or ⌥) lands depends on the drawn line | 3, 1, 8, 5 | `- see [link](https://x.com) now` / `- the plan 😀`, ↑ from the end of line 2, type `1` → `now1` / `no1w` | The two text layouts place the letters differently |
| The old editor cuts an emoji in half when a mark lands on it | 2, 2, 2, 1 | `### http://x.com`, ⌘B at the start, type 😀 → two broken characters / 😀 | An old fault that loses the person's emoji; native keeps it |
| Everything else, one or two sessions each | 4, 4, 9, 4 | See below | Not found to share a cause; fixing each is a rule of its own |

Package 14.11 ran D, 991816 and the review seed again, on the same recordings:

| Sessions | Same before → now | WORDS or PARTED before → now | MARKS | DEPTH | SELECTION |
|---|---|---|---|---|---|
| D (602214, 1,943 of 2,000) | 1,847 → 1,849 (95.2%) | 13 → 12 | 53 | 24 → 23 | 6 |
| 991816 (492 of 500) | 464 → 464 (94.3%) | 3 | 15 | 8 | 2 |
| Review (917312, 331 of 340) | 320 → 321 (97.0%) | 0 | 5 | 4 | 2 → 1 |

The others in D, shortest steps: Backspace in an empty code block after a list now goes to the list's
last item, as in the old editor (976). Typing `ab cd`, ⌥⌫, →, ⌥←, ⌥⌦ beside an
emoji leaves different words (1214). A table made inside a list item, then ⇧Tab, a selection and `@`,
ended the list only in the old editor (1807). This case now matches. One session (730) differs in the whole run
and not when run alone. In A, B and C the same group also holds: typing over a selection that runs
from a code block into other blocks, or over everything just made into code, where the old editor
drops more than native (24 short cases tried in 14.11 all match, and those sessions cannot be made
again); and two sessions that also differ only in the whole run.

Review seed 991816 recorded 492 of 500 sessions. Eight named a place missing from the old
document. Four differed in words before review, three after (176, 392, 469). None parted.
Shift+Tab from the first cell now reaches the enclosing list, fixing 234 and D 1807. Typing from
empty code through the end of a quote stays in code. The table above gives the original runs.

Review seed 470225 recorded 290 of 300 sessions. 274 matched exactly, eight differed in undo
depth, five in formatting and one in selection. In the two with different words, native kept
extra text after Tab in a checklist (49) and the two demo rosters suggested different names (191).
All 18 checks of ⇧↑ and ⇧↓ at the top and bottom rows of a three-column table matched.

Still different: ⇧ and a horizontal arrow that takes a selection in words out of a table, or into one from
outside. Chrome picks where it ends and the old editor's table plugin then pulls it back, so ⇧→
from the end of the last cell leaves a caret before the table, and six ⇧→ from the start of “Finn”
in the field test copy both headers where native copies “Finn”. Native stays where it is or runs
on into the next cell.

Tab and ⇧Tab bring offscreen boxes into view, including the last box when coming back from the first card or the line under the text.

## Gaps and spelling findings

- **Spelling:** words the Mac's checker marks are dotted red as the old app's Chromium does
  (`applications/native/src/spelling.rs`, `crates/spell`), in a document being written and in the
  shared text fields (`design/`, the document's title). No suggestions menu: the old app has none.
  A text is asked about once, without the window waiting. A checklist shows marks in the item with
  the caret. Leaving a field while typing pauses the check until focus returns. Rune can start the
  dots 1px further right. Electron and Rune draw round dots; software-rendered Chromium draws
  squares. `El::spellcheck` is not used: it draws 3pt solid dots and adds a suggestions menu.

  Settled in the old app under Electron 43 (the app's own window settings):

  | Old field | Marked |
  |---|---|
  | Message box, comment, proposed text, review reason, workflow prompt | yes; kept after it loses focus |
  | Title, link address, pin, Find and Ask, names, plugin's Where, setup and first-start fields | yes; only while it has focus |
  | App's page (`spellCheck={false}`), workflow time (`type="time"`) | no |

  Chromium also leaves `number` and `password` inputs and read-only text unmarked; the old app has
  none it matters for. Marks come when a person clicks or tabs into a field or types, not from a
  script's `focus()` alone. Native marks a filled field on programmatic focus too. Rune gives
  the field a focus flag but no indication whether the app or a click focused it. Words are
  the Mac checker's: `@name`, addresses and words in capitals are not marked, `/word`, `#word`
  and words in backticks are.
- **Line breaks:** a space takes room at a line's end, as in the old text (`white-space:
  break-spaces`): a 0.001-point box after each space, with a second between consecutive spaces
  (`design/doc.rs`, `words`). Code blocks,
  comment cards and messages break as before, as in the old app. Over 1,500 random lines the line
  count matches Chrome in 1,471 (1,352 before); in the 650 without an address or a dash, in 646
  both times. What is left: where an address or a dash may break differs, and in a column narrower
  than a word the last letter moves down with its space. With row reuse, the debug test
  `a_key_press_in_a_long_document` measured 4.8–4.9 ms per key in a 200-row table and
  2.5–2.8 ms in 2,500 plain paragraphs (medians). With `RUNE_VERIFY_MEMO=panic` Rune
  rebuilds reused rows to check them and the table still exceeds the 8 ms limit.
- **Differs while writing:** the cases in `field_tests.rs`, `DIFFER`: a press between two rules
  alone in a quote; a drag let go just under a paragraph that a rule or table follows;
  drags in a document that begins and ends with a rule;
  ⌘↑ on cells picked by keys. Beside them: some deletes at nested list and cell boundaries (counted under Ordinary
  edits); Control+Y does not put back what was killed in another field (the message box): Rune's kill
  buffer is private to its runtime; holding an
  arrow at the window's edge moves slower (a move that scrolls takes about 7 frames); a selection
  stops at each line's last glyph, where Chrome goes one space further past a wrapped line or block.
  Rune suppresses padding at interior breaks (`wrapped_edge_pads`). The selection rectangles come
  after layout, without the byte ranges or break kind needed to paint just those edges behind the
  glyphs. The `⠿` handle moves no block in either app, and `Cmd+Y` redoes in both.

## Next packages, in order (each sized for one agent)

1. **Slash menu and @ mention** (8.8, ~450 lines): **`/` slash menu** (block picker with keyboard
   navigation) and **`@` mention** picker (people/agents) anchored to the caret.
2. **VoiceOver/IME hand test** (8.11): VoiceOver, Japanese/dead-key IME and Edit menu shortcuts
   in `applications/native`, by hand.
