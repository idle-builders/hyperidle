//! The field on a page of its own, through Rune's headless driver: real pointer, key and input
//! method events, and a clipboard of its own, never the person's.

use super::*;
use crate::composer::mention::Mentionable;
use crate::design::{self, Look};
use hyperidle_editor::{Format, Frame};
use rune::clipboard::{ClipboardContent, MemoryClipboard};
use rune::{App, AppSpec, Cx, Env, Runtime};
use serde_json::{Value, json};
use std::time::Instant;

struct Page {
    zoom: f32,
    field: Field,
    writing: Option<Target<Page>>,
    changes: u32,
    /// The words the last release of a selection told of.
    told: Option<(Pos, Pos)>,
}

impl Writes for Page {
    fn writing(&mut self) -> &mut Option<Target<Self>> {
        &mut self.writing
    }

    /// The name the old editor's world offers first.
    fn people(&self) -> Vec<Mentionable> {
        let row = serde_json::json!({ "id": "builder", "name": "Builder", "kind": "agent" });
        crate::composer::mention::mentionables([&row].into_iter(), "")
    }

    fn released(&mut self, places: Option<(Pos, Pos)>, _tx: &mut Tx) {
        self.told = places;
    }
}

fn the_field(page: &mut Page) -> Option<&mut Field> {
    Some(&mut page.field)
}

fn changed(page: &mut Page, _: &mut Tx) {
    page.changes += 1;
}

fn page_view(page: &Page, cx: &mut Cx<Page>) -> El {
    cx.zoom(page.zoom);
    let theme = design::apply(Look::Light, false, false);
    design::controls::defaults(cx, theme);
    page::detail(
        None,
        [page::doc_page([
            el().key("elsewhere")
                .h(20.)
                .focusable(true)
                .child(rune::text("Title")),
            view(page, &page.field, the_field, changed, Default::default()).0,
        ])],
    )
}

fn app(markdown: &str) -> App<Page> {
    let mut field = Field::default();
    field.set_text(markdown);
    app_of(field)
}

fn app_of(field: Field) -> App<Page> {
    App::new(AppSpec {
        poll: Some(|s, _, tx| assist::poll(s, tx, the_field)),
        fonts: design::FONTS,
        families: (design::FONT_UI, design::FONT_MONO),
        ..AppSpec::without_init("Field", (900., 600.), page_view)
    })
    .with_state(Page {
        told: None,
        zoom: 1.,
        field,
        writing: None,
        changes: 0,
    })
    .on_ime(ime)
}

struct Window {
    rt: Runtime<Page>,
    board: MemoryClipboard,
    clock: f64,
}

impl Window {
    fn open(markdown: &str) -> Window {
        Window::of(app(markdown))
    }

    fn of(app: App<Page>) -> Window {
        let mut rt = app.headless_runtime((900., 600.), Env::new(false, 1.));
        let board = rune::clipboard::memory();
        rt.use_clipboard(&board);
        let mut window = Window {
            rt,
            board,
            clock: 0.,
        };
        window.settle();
        window
    }

    /// Draws frames so what waits for layout has run: a move that scrolls takes seven.
    fn settle(&mut self) {
        for _ in 0..10 {
            self.clock += 0.05;
            self.rt.frame(self.clock);
        }
    }

    fn key_with(&mut self, key: Key, mods: Mods) {
        self.rt.key(KeyEvent { key, mods });
        self.settle();
    }

    fn key(&mut self, key: Key) {
        self.key_with(key, Mods::default());
    }

    fn command(&mut self, c: char) {
        self.key_with(Key::Command(c), cmd());
    }

    fn control(&mut self, c: char) {
        self.key_with(Key::Text(c.to_string()), ctrl());
    }

    fn write(&mut self, text: &str) {
        for c in text.chars() {
            self.key(Key::Text(c.to_string()));
        }
    }

    fn editor(&self) -> &Editor {
        &self.rt.state.field.editor
    }

    fn block(&self, text: &str) -> usize {
        let found = self.editor().blocks().iter().position(|b| b.text() == text);
        found.unwrap_or_else(|| panic!("no block {text:?}"))
    }

    /// Where a drawn block is.
    fn rect(&self, block: usize) -> [f32; 4] {
        let key = format!("{PREFIX}t{block}");
        let found = self.rt.elements().into_iter().find(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.rsplit('/').next() == Some(&key))
        });
        found
            .unwrap_or_else(|| panic!("{key} is not on screen"))
            .rect
    }

    fn middle(&self, text: &str) -> (f32, f32) {
        let [x, y, w, h] = self.rect(self.block(text));
        (x + w / 2., y + h / 2.)
    }

    /// A point at the start of a block's first line.
    fn left_of(&self, text: &str) -> (f32, f32) {
        let [x, y, _, _] = self.rect(self.block(text));
        (x + 1., y + 12.)
    }

    fn press(&mut self, (x, y): (f32, f32)) {
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.settle();
    }

    fn click(&mut self, at: (f32, f32)) {
        // The press before is forgotten, so this is not its double click.
        self.rt.state.field.pressed.0 = -100.;
        self.press(at);
    }

    fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.rt.state.field.pressed.0 = -100.;
        self.rt.pointer_down(from.0, from.1);
        self.settle();
        self.rt.pointer_move(to.0, to.1);
        self.settle();
        self.rt.pointer_up(to.0, to.1);
        self.settle();
    }

    /// Puts the caret at the start of the block holding `text`.
    fn start_of(&mut self, text: &str) {
        let at = self.left_of(text);
        self.click(at);
        self.key_with(Key::Left, cmd());
    }

    fn head(&self) -> (String, usize) {
        let head = self.editor().selection().head;
        (self.editor().blocks()[head.block].text(), head.offset)
    }

    fn selected(&self) -> (usize, usize) {
        let sel = self.editor().selection();
        (sel.start().offset, sel.end().offset)
    }

    fn saved(&self) -> String {
        self.rt.state.field.markdown()
    }

    fn scrolled(&self) -> f32 {
        self.rt
            .scroll_offset_f64(page::SCROLL)
            .map_or(0., |o| o.1 as f32)
    }
}

const DOC: &str =
    "Alpha beta\n\n- one\n  - nested\n\n| Name | Owner |\n|---|---|\n| Editor | Finn |\n\nomega";

fn shift() -> Mods {
    Mods {
        shift: true,
        ..Mods::default()
    }
}

fn alt() -> Mods {
    Mods {
        alt: true,
        ..Mods::default()
    }
}

fn cmd() -> Mods {
    Mods {
        cmd: true,
        ..Mods::default()
    }
}

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        ..Mods::default()
    }
}

#[test]
fn dragging_and_typing_replace_across_blocks() {
    let mut w = Window::open(DOC);
    let (from, to) = (w.left_of("Alpha beta"), w.middle("nested"));
    w.drag(from, to);
    assert_eq!(w.editor().selection().start(), Pos::new(0, 0));
    assert_eq!(w.head().0, "nested");
    let rest = "nested"[w.head().1..].to_owned();
    w.write("X");
    assert!(
        w.saved().starts_with(&format!("X{rest}\n")),
        "{}",
        w.saved()
    );
    assert_eq!(w.rt.state.changes, 1);
}

#[test]
fn shift_arrows_stop_at_the_table_edges() {
    let mut w = Window::open(DOC);
    w.start_of("nested");
    for _ in 0.."nested".len() + 3 {
        w.key_with(Key::Right, shift());
    }
    // The old editor's selection does not stretch into a table from before it.
    assert_eq!(w.head(), ("nested".into(), 6));
    for _ in 0..3 {
        w.key_with(Key::Left, shift());
    }
    assert_eq!(w.head(), ("nested".into(), 3));
    w.start_of("Finn");
    for _ in 0..6 {
        w.key_with(Key::Right, shift());
    }
    // Native stops here. The old editor jumps back and selects both header cells.
    assert_eq!(w.head(), ("Finn".into(), 4));
    w.command('c');
    assert_eq!(w.board.text().as_deref().map(String::as_str), Some("Finn"));
    w.write("y");
    assert!(w.saved().contains("| Editor | y |"), "{}", w.saved());
    assert!(w.saved().ends_with("omega"), "{}", w.saved());
}

#[test]
fn up_down_and_word_line_and_paragraph_moves() {
    let long = "word ".repeat(40);
    let mut w = Window::open(&format!(
        "short\n\n{long}\n\n| A | B |\n|---|---|\n| c | d |\n\nlast"
    ));
    let long = long.trim_end();
    w.start_of("short");
    w.key(Key::Down);
    assert_eq!(w.head(), (long.into(), 0));
    w.key_with(Key::Right, cmd());
    let first_line = w.head().1;
    assert!(
        first_line > 20 && first_line < long.len() - 20,
        "{first_line}"
    );
    w.key_with(Key::Left, cmd());
    assert_eq!(w.head().1, 0);
    w.key_with(Key::Right, alt());
    assert_eq!(w.head().1, 4);
    w.key_with(Key::Right, alt());
    assert_eq!(w.head().1, 9);
    w.key_with(Key::Left, alt());
    assert_eq!(w.head().1, 5);
    // Option+Up and Down go to the ends of the paragraph, and Down then on to the next one.
    w.key_with(Key::Up, alt());
    assert_eq!(w.head().1, 0);
    w.key_with(Key::Up, alt());
    assert_eq!(w.head(), ("short".into(), 0));
    w.key_with(Key::Down, alt());
    assert_eq!(w.head(), ("short".into(), 5));
    w.key_with(Key::Down, alt());
    assert_eq!(w.head(), (long.into(), long.len()));
    w.key_with(Key::Down, alt());
    assert_eq!(w.head(), ("A".into(), 1));
    w.start_of("short");
    w.key(Key::Down);
    w.key(Key::Down);
    assert_eq!(w.head().0, long);
    // The long paragraph is four lines.
    w.key(Key::Down);
    w.key(Key::Down);
    w.key(Key::Down);
    assert_eq!(w.head().0, "A");
    w.key(Key::Down);
    assert_eq!(w.head().0, "c");
    w.key(Key::Down);
    assert_eq!(w.head().0, "last");
    w.key(Key::Up);
    assert_eq!(w.head().0, "c");
    w.key_with(Key::Up, cmd());
    assert_eq!(w.head(), ("short".into(), 0));
    w.key_with(Key::Down, cmd());
    assert_eq!(w.head(), ("last".into(), 4));
    w.key_with(Key::Backspace, alt());
    assert_eq!(w.head(), ("".into(), 0));
    // With Shift as well, a paragraph at the same place across.
    w.start_of("short");
    w.key_with(
        Key::Down,
        Mods {
            shift: true,
            ..alt()
        },
    );
    assert_eq!(w.head().0, long);
    assert_eq!(w.editor().selection().anchor, Pos::new(0, 0));
    assert_eq!(w.rt.state.changes, 1);
}

#[test]
fn command_backspace_deletes_to_the_start_of_the_drawn_line() {
    let long = "word ".repeat(40);
    let mut w = Window::open(&long);
    let block = long.trim_end();
    w.start_of(block);
    w.key(Key::Down);
    w.key_with(Key::Right, cmd());
    let end = w.head().1;
    w.key_with(Key::Left, cmd());
    let start = w.head().1;
    w.key_with(Key::Right, cmd());
    w.key_with(Key::Backspace, cmd());
    assert!(start > 0);
    assert_eq!(w.head().1, start);
    assert_eq!(w.head().0.len(), block.len() - (end - start));
    // ⌘ with forward delete does nothing.
    w.key_with(Key::Delete, cmd());
    assert_eq!(w.head().0.len(), block.len() - (end - start));
}

#[test]
fn the_macs_control_keys_move_and_delete() {
    let mut w = Window::open("alpha beta\n\ngamma");
    w.start_of("alpha beta");
    w.control('e');
    assert_eq!(w.head().1, 10);
    w.control('a');
    assert_eq!(w.head().1, 0);
    w.control('f');
    w.control('f');
    w.control('b');
    assert_eq!(w.head().1, 1);
    w.control('n');
    assert_eq!(w.head().0, "gamma");
    w.control('p');
    assert_eq!(w.head().0, "alpha beta");
    w.control('d');
    w.control('h');
    assert_eq!(w.saved(), "pha beta\n\ngamma");
    w.key_with(Key::Delete, alt());
    assert_eq!(w.saved(), " beta\n\ngamma");
    // Control+K is left to the app, whose Find it opens.
    let before = w.saved();
    w.control('k');
    assert_eq!(w.saved(), before);
}

#[test]
fn page_keys_scroll_and_with_shift_or_option_take_the_caret() {
    let doc: String = (0..200).map(|n| format!("line {n}\n\n")).collect();
    let mut w = Window::open(&doc);
    w.start_of("line 0");
    w.key(Key::End);
    w.settle();
    assert!(w.scrolled() > 1000.);
    w.key(Key::Home);
    w.settle();
    assert_eq!(w.scrolled(), 0.);
    w.key(Key::PageDown);
    w.settle();
    assert!(w.scrolled() > 300.);
    assert_eq!(w.head().0, "line 0");
    w.key(Key::PageUp);
    w.settle();
    w.key_with(Key::PageDown, alt());
    w.settle();
    let down = w.editor().selection().head.block;
    assert!(down > 8, "{down}");
    assert!(w.editor().selection().is_empty());
    w.key_with(Key::PageUp, shift());
    w.settle();
    assert!(w.editor().selection().head.block < down);
    assert_eq!(w.editor().selection().anchor.block, down);
    w.key_with(Key::End, shift());
    assert_eq!(w.editor().selection().head.block, 199);
    w.key_with(Key::Home, shift());
    assert_eq!(w.editor().selection().head, Pos::new(0, 0));
}

#[test]
fn a_double_click_takes_the_word_and_a_third_the_paragraph() {
    let mut w = Window::open("don't stop 3,5 hi-there\n\nnext words");
    w.start_of("next words");
    let [x, y, _, h] = w.rt.state.field.caret;
    let at = (x + 4., y + h / 2.);
    w.click(at);
    w.press(at);
    assert_eq!(w.selected(), (0, 4));
    w.press(at);
    assert_eq!(w.selected(), (0, 10));
    // A double click held and dragged goes on by words.
    w.click(at);
    w.rt.pointer_down(at.0, at.1);
    w.settle();
    w.rt.pointer_move(at.0 + 60., at.1);
    w.settle();
    w.rt.pointer_up(at.0 + 60., at.1);
    w.settle();
    assert_eq!(w.selected(), (0, 10));
    assert_eq!(word_at("don't stop", 1), 0..5);
    assert_eq!(word_at("a 3,5.2 b", 4), 2..7);
    assert_eq!(word_at("hi-there", 2), 2..3);
    assert_eq!(word_at("a  b", 1), 1..3);
}

#[test]
fn shift_click_extends_and_a_click_on_a_link_only_places_the_caret() {
    let mut w = Window::open("see [the link](https://example.com) here\n\nbelow");
    w.start_of("see the link here");
    let [x, y, _, h] = w.rt.state.field.caret;
    w.click((x + 50., y + h / 2.));
    let at = w.head().1;
    assert!(at > 4 && at < 12, "{at}");
    assert!(w.editor().selection().is_empty());
    let below = w.left_of("below");
    // Shift held down, as the window hears it.
    w.rt.physical_input(rune::PhysicalInput::Modifiers(shift()));
    w.click(below);
    assert_eq!(w.editor().selection().anchor, Pos::new(0, at));
    assert_eq!(w.head(), ("below".into(), 0));
}

#[test]
fn a_press_ticks_a_box_and_tab_moves_in_lists_and_tables() {
    let mut w = Window::open("- [ ] first\n- [ ] second\n\n| A | B |\n|---|---|\n| c | d |");
    let (x, y) = w.rt.find(&format!("{PREFIX}check1")).expect("a box");
    w.click((x, y));
    assert!(
        w.saved().contains("- [ ] first\n\n- [x] second"),
        "{}",
        w.saved()
    );
    assert_eq!(w.rt.state.changes, 1);
    assert!(w.rt.state.field.focused);
    w.start_of("second");
    w.key(Key::Tab);
    assert!(w.saved().contains("\n  - [x] second"), "{}", w.saved());
    w.key_with(Key::Tab, shift());
    assert!(w.saved().contains("\n- [x] second"), "{}", w.saved());
    w.start_of("B");
    w.key(Key::Tab);
    assert_eq!(w.head(), ("c".into(), 1));
    w.write("x");
    w.key_with(Key::Tab, shift());
    w.write("y");
    assert!(
        w.saved().contains("| A | y |\n| --- | --- |\n| x | d |"),
        "{}",
        w.saved()
    );
}

#[test]
fn tab_reaches_a_box_below_what_is_built_and_space_ticks_it() {
    let long = "A line.\n\n".repeat(120) + "- [ ] far down";
    let mut w = Window::open(&long);
    w.start_of("A line.");
    w.key(Key::Tab);
    let on_box = w.rt.elements().into_iter().find(|e| e.focused);
    let on_box = on_box.and_then(|e| e.key);
    let box_key = format!("{PREFIX}check0");
    assert_eq!(on_box.as_deref(), Some(box_key.as_str()));
    assert!(w.scrolled() > 100., "{}", w.scrolled());
    w.key(Key::Text(" ".into()));
    assert!(w.saved().contains("- [x] far down"), "{}", w.saved());
}

#[test]
fn typing_on_a_box_that_the_text_takes_away_goes_nowhere_after_the_first_letter() {
    let mut w = Window::open("- [ ] a\n\n");
    w.start_of("a");
    w.key(Key::Tab);
    w.command('a');
    w.write("more");
    assert_eq!(w.saved().trim(), "m");
}

#[test]
fn tab_back_from_another_field_writes_at_the_start() {
    let mut w = Window::open("one\n\ntwo\n\n- [ ] a");
    w.start_of("two");
    w.key(Key::Tab);
    w.key_with(Key::Tab, shift());
    w.write("x");
    assert!(w.saved().starts_with("one\n\nxtwo"), "{}", w.saved());
    w.rt.update(|s, tx| {
        s.field.left_for_a_field();
        tx.focus("elsewhere", false);
    });
    w.settle();
    w.key(Key::Tab);
    w.write("y");
    assert!(w.saved().starts_with("yone"), "{}", w.saved());
}

#[test]
fn tab_from_beside_a_table_leaves_the_text() {
    let mut w = Window::open("Before.\n\n---\n\n| a |\n|---|\n| b |\n\nThe end.");
    let rule = w.rt.find(&format!("{PREFIX}r1")).expect("the rule");
    w.click(rule);
    w.key(Key::Right);
    let held = w.editor().selection().hold;
    assert!(matches!(held, Hold::Gap { .. }), "{held:?}");
    let before = w.saved();
    w.key(Key::Tab);
    assert_eq!(w.saved(), before);
    assert!(!w.rt.state.field.focused);
}

#[test]
fn converting_block_above_a_checklist_keeps_checkbox_indices_in_sync() {
    let mut w = Window::open("first\n\nmiddle\n\n- [ ] second");
    w.start_of("first");
    w.key_with(
        Key::Command('9'),
        Mods {
            shift: true,
            ..cmd()
        },
    );
    assert_eq!(w.saved(), "- [ ] first\n\nmiddle\n\n- [ ] second");
    let (x, y) =
        w.rt.find(&format!("{PREFIX}check1"))
            .expect("second checkbox");
    w.click((x, y));
    assert_eq!(w.saved(), "- [ ] first\n\nmiddle\n\n- [x] second");
}

#[test]
fn copy_cut_paste_undo_and_redo() {
    let mut w = Window::open("## Head\n\n- **one**\n- two\n\nend");
    w.start_of("Head");
    for _ in 0.."Head one two".len() {
        w.key_with(Key::Right, shift());
    }
    w.command('c');
    assert_eq!(
        w.board.text().as_deref().map(String::as_str),
        Some("Head\n\n\n\n\n\none\n\n\n\ntwo")
    );
    w.start_of("end");
    w.key_with(Key::Right, cmd());
    w.command('v');
    assert!(
        w.saved().ends_with("endHead\n\n- **one**\n- two"),
        "{}",
        w.saved()
    );
    let pasted = w.saved();
    w.command('z');
    assert!(w.saved().ends_with("\n\nend"), "{}", w.saved());
    w.key_with(
        Key::Command('z'),
        Mods {
            shift: true,
            ..cmd()
        },
    );
    assert_eq!(w.saved(), pasted);
    w.command('a');
    w.command('x');
    // Select all then cut leaves an empty plain paragraph, as in the old editor.
    assert_eq!(w.saved(), "");
    w.board.set_text("from elsewhere");
    w.command('v');
    assert_eq!(w.saved(), "from elsewhere");
}

#[test]
fn another_apps_text_pastes_with_its_shape_or_plain() {
    let html = "<h2>Plan</h2><ul><li><a href=\"ftp://a.example\">one</a></li></ul>";
    let from = |text: &str| ClipboardContent::new(text).with_html(html);
    let mut w = Window::open("");
    w.click(w.middle(""));
    w.board.set_content(from("Plan one"));
    w.command('v');
    assert_eq!(w.saved(), "## Plan\n\n- [one](ftp://a.example)");
    // ⇧⌘V and ⌥⇧⌘V take the words alone.
    for key in ['v', '◊'] {
        w.command('a');
        let mods = Mods {
            shift: true,
            alt: key == '◊',
            ..cmd()
        };
        w.key_with(Key::Command(key), mods);
        assert_eq!(w.saved(), "Plan one");
    }
}

#[test]
fn code_from_vs_code_pastes_as_a_code_block() {
    // Chromium's list of named forms: one, `vscode-editor-data`.
    let mut data = vec![0; 4];
    data.extend(1u32.to_le_bytes());
    for word in ["vscode-editor-data", r#"{"mode":"rust"}"#] {
        let units: Vec<u16> = word.encode_utf16().collect();
        data.extend((units.len() as u32).to_le_bytes());
        data.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        data.resize(data.len().next_multiple_of(4), 0);
    }
    let mut w = Window::open("");
    w.click(w.middle(""));
    let content =
        ClipboardContent::new("let a = 1;").with_type("org.chromium.web-custom-data", data);
    w.board.set_content(content);
    w.command('v');
    assert_eq!(w.saved(), "```rust\nlet a = 1;\n```");
}

#[test]
fn typing_shortcuts_and_the_command_shortcuts_make_blocks() {
    let mut w = Window::open("");
    let start = w.middle("");
    w.click(start);
    w.write("# Title");
    w.key(Key::Enter);
    w.write("- a **b** c");
    w.key(Key::Enter);
    w.key(Key::Enter);
    w.write("[ ] do");
    w.key(Key::Enter);
    w.key(Key::Enter);
    w.write("> said");
    assert_eq!(w.saved(), "# Title\n\n- a **b** c\n\n- [ ] do\n\n> said");
    let mut w = Window::open("word");
    w.start_of("word");
    let with = |w: &mut Window, c, alt: bool| {
        let mods = Mods {
            shift: !alt,
            alt,
            ..cmd()
        };
        w.key_with(Key::Command(c), mods);
        w.saved()
    };
    assert_eq!(with(&mut w, '3', true), "### word");
    assert_eq!(with(&mut w, '3', true), "word");
    assert_eq!(with(&mut w, '8', false), "- word");
    assert_eq!(with(&mut w, '7', false), "1. word");
    assert_eq!(with(&mut w, '9', false), "- [ ] word");
    assert_eq!(with(&mut w, '0', true), "word");
    assert_eq!(with(&mut w, 'b', false), "> word");
    assert_eq!(with(&mut w, 'b', false), "word");
    assert_eq!(with(&mut w, 'c', true), "```\nword\n```");
    assert_eq!(with(&mut w, 'c', true), "word");
    w.command('a');
    w.command('e');
    assert_eq!(w.saved(), "`word`");
    w.command('e');
    assert_eq!(with(&mut w, 's', false), "~~word~~");
    w.command('b');
    assert_eq!(w.saved(), "**~~word~~**");
}

#[test]
fn composing_text_stays_out_of_the_document_until_committed() {
    let mut w = Window::open("a **bold** end\n\n| A |\n|---|\n| cell |");
    for block in ["a bold end", "cell"] {
        w.start_of(block);
        w.key(Key::Right);
        w.key(Key::Right);
        w.key(Key::Right);
        let before = w.saved();
        let caret = w.rt.state.field.caret;
        w.rt.ime(Ime::Preedit("´".into(), Some((2, 2)), Vec::new()));
        w.settle();
        assert_eq!(w.saved(), before);
        // The candidate window is at the caret, past the composed mark.
        let area = w.rt.ime_area().expect("the input method is on");
        assert!(
            area[0] > caret[0] && area[0] < caret[0] + 30.,
            "{area:?} {caret:?}"
        );
        assert!((area[1] - caret[1]).abs() < 2., "{area:?} {caret:?}");
        w.rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
        w.rt.ime(Ime::Commit("é".into()));
        w.settle();
        for part in ["n", "ni", "nih"] {
            w.rt.ime(Ime::Preedit(
                part.into(),
                Some((part.len(), part.len())),
                Vec::new(),
            ));
            w.settle();
        }
        w.rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
        w.rt.ime(Ime::Commit("你好".into()));
        w.settle();
    }
    assert!(
        w.saved().starts_with("a **bé你好old** end"),
        "{}",
        w.saved()
    );
    assert!(w.saved().contains("| celé你好l |"), "{}", w.saved());
}

#[test]
fn focus_takes_and_gives_keys_and_the_input_method() {
    let mut w = Window::open("some text");
    // Nothing is typed, composed or blinking before the field has focus.
    w.write("x");
    assert_eq!(w.saved(), "some text");
    assert!(w.rt.ime_area().is_none());
    w.rt.update(|s, tx| s.field.focus(tx));
    w.settle();
    assert_eq!(w.head(), ("some text".into(), 0));
    assert!(w.rt.ime_area().is_some());
    w.write("x");
    assert_eq!(w.saved(), "xsome text");
    // Moving the caret is not a change.
    w.key(Key::Right);
    assert_eq!(w.rt.state.changes, 1);
    let (x, y) = w.rt.find("elsewhere").expect("the other element");
    w.click((x, y));
    assert!(!w.rt.state.field.focused);
    w.write("y");
    assert_eq!(w.saved(), "xsome text");
    assert!(w.rt.ime_area().is_none());
    // The app's own shortcuts are not taken.
    w.rt.update(|s, tx| s.field.focus(tx));
    w.settle();
    let mut tx = Tx::default();
    for c in ['k', '[', ']', ',', '1', 'r', 'u'] {
        let event = KeyEvent {
            key: Key::Command(c),
            mods: cmd(),
        };
        let target = Target {
            field: the_field,
            changed,
        };
        assert!(!key(&mut w.rt.state, target, &event, &mut tx), "{c}");
    }
}

#[test]
fn a_caret_in_a_part_not_drawn_is_brought_into_view() {
    let doc: String = (0..600).map(|n| format!("line {n}\n\n")).collect();
    let mut w = Window::open(&doc);
    w.start_of("line 0");
    w.key_with(Key::Down, cmd());
    assert_eq!(w.head().0, "line 599");
    let [_, y, _, h] = w.rect(599);
    assert!(y > 0. && y + h <= 600., "{y}");
    // Scrolled far away, typing comes back to the caret.
    w.key(Key::Home);
    assert_eq!(w.scrolled(), 0.);
    w.write("!");
    assert_eq!(w.head().0, "line 599!");
    let [_, y, _, h] = w.rect(599);
    assert!(y > 0. && y + h <= 600., "{y}");
}

#[test]
fn a_click_outside_the_text_leaves_it_alone() {
    let mut w = Window::open("one\n\ntwo");
    w.start_of("one");
    w.click((500., 560.));
    assert_eq!(w.saved(), "one\n\ntwo");
    assert!(!w.rt.state.field.focused);
}

#[test]
fn dragging_past_the_edge_scrolls_and_the_caret_stays_in_sight() {
    let doc: String = (0..200).map(|n| format!("line {n}\n\n")).collect();
    let mut w = Window::open(&doc);
    let from = w.left_of("line 0");
    w.rt.pointer_down(from.0, from.1);
    w.settle();
    // Past the foot of the window, held still.
    w.rt.pointer_move(from.0, 700.);
    for _ in 0..200 {
        w.rt.update(|s, tx| {
            tick(s, tx);
        });
        w.settle();
        if w.editor().selection().head.block > 40 {
            break;
        }
    }
    let head = w.editor().selection().head.block;
    assert!(head > 40, "scrolled only to block {head}");
    w.rt.pointer_up(from.0, 700.);
    w.settle();
    // Keys bring the caret back and keep it on screen.
    w.command('a');
    w.key(Key::Left);
    for _ in 0..40 {
        w.key(Key::Down);
    }
    let caret = w.rt.state.field.caret;
    assert_eq!(w.editor().selection().head.block, 40);
    assert!(caret[1] >= 0. && caret[1] + caret[3] <= 600., "{caret:?}");
}

#[test]
fn a_screen_reader_sees_one_text_field_with_text_and_selection() {
    let mut w = Window::open("Hello **world**\n\n- [ ] item");
    let mut link = rune::AccessibilityLink::new();
    link.activate();
    link.service(&mut w.rt, "Window");
    w.start_of("Hello world");
    w.key_with(Key::Right, alt());
    w.key_with(Key::Right, shift());
    link.service(&mut w.rt, "Window");
    let tree = w.rt.accessibility_tree();
    let fields: Vec<_> = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == rune::a11y::Role::MultilineTextInput)
        .collect();
    assert_eq!(fields.len(), 1);
    let (id, field) = fields[0];
    assert_eq!(field.value(), Some("Hello world\nitem\n"));
    assert!(tree.focus == *id);
    let selection = field.text_selection().expect("a selection");
    assert_eq!(
        selection.anchor.character_index + 1,
        selection.focus.character_index
    );
    // What the screen reader asks for comes back to the editor.
    let target = Target {
        field: the_field,
        changed,
    };
    assert!(assist(
        &mut w.rt.state,
        target,
        A11yTextAction::SetTextSelection {
            anchor: 12,
            focus: 16
        },
        &mut Tx::default(),
    ));
    assert_eq!(w.head(), ("item".into(), 4));
}

/// The window as an assistive program sees it: the field's text, and where it says every
/// letter is (`[x, y, w]` and the line's height).
struct Told {
    tree: rune::a11y::TreeUpdate,
    text: String,
    letters: Vec<[f32; 4]>,
}

impl Told {
    fn node(&self, id: rune::a11y::NodeId) -> &rune::a11y::Node {
        &self
            .tree
            .nodes
            .iter()
            .find(|n| n.0 == id)
            .expect("a node")
            .1
    }

    fn field(&self) -> &rune::a11y::Node {
        let role = rune::a11y::Role::MultilineTextInput;
        &self
            .tree
            .nodes
            .iter()
            .find(|n| n.1.role() == role)
            .expect("the field")
            .1
    }

    /// Where the field's own coordinates start in the window: a node's are its parents'.
    fn origin(&self, id: rune::a11y::NodeId, at: [f32; 2]) -> Option<[f32; 2]> {
        let node = self.node(id);
        let [x, y] = node.transform().map_or([0., 0.], |t| {
            let c = t.as_coeffs();
            [c[4] as f32, c[5] as f32]
        });
        let at = [at[0] + x, at[1] + y];
        if node.role() == rune::a11y::Role::MultilineTextInput {
            return Some(at);
        }
        node.children().iter().find_map(|&c| self.origin(c, at))
    }

    fn walk(&self, node: &rune::a11y::Node, text: &mut String, letters: &mut Vec<[f32; 4]>) {
        if node.role() == rune::a11y::Role::TextRun {
            let value = node.value().unwrap_or_default();
            let bounds = node.bounds().unwrap_or_default();
            let at = node.character_positions().unwrap_or_default();
            let wide = node.character_widths().unwrap_or_default();
            let mut from = 0;
            for (k, &len) in node.character_lengths().iter().enumerate() {
                text.push_str(&value[from..from + len as usize]);
                from += len as usize;
                let x = bounds.x0 as f32 + at.get(k).copied().unwrap_or(0.);
                let w = wide.get(k).copied().unwrap_or(0.);
                let h = (bounds.y1 - bounds.y0) as f32;
                letters.push([x, bounds.y0 as f32, w, h]);
            }
        }
        for &child in node.children() {
            self.walk(self.node(child), text, letters);
        }
    }

    /// The nodes of one role, as the reader meets them.
    fn all(&self, role: rune::a11y::Role) -> Vec<&rune::a11y::Node> {
        let found = self.tree.nodes.iter().filter(|n| n.1.role() == role);
        found.map(|n| &n.1).collect()
    }

    /// The box of the letter at char `n` of the first `words`.
    fn letter(&self, words: &str, n: usize) -> [f32; 4] {
        let at = self
            .text
            .find(words)
            .unwrap_or_else(|| panic!("{words:?} is not told"));
        self.letters[self.text[..at].chars().count() + n]
    }
}

impl Window {
    fn reader(&mut self) -> rune::AccessibilityLink {
        let mut link = rune::AccessibilityLink::new();
        link.activate();
        link.service(&mut self.rt, "Window");
        link
    }

    fn told(&mut self, link: &mut rune::AccessibilityLink) -> Told {
        self.settle();
        link.service(&mut self.rt, "Window");
        self.settle();
        let tree = self.rt.accessibility_tree();
        let mut told = Told {
            tree,
            text: String::new(),
            letters: Vec::new(),
        };
        let (mut text, mut letters) = (String::new(), Vec::new());
        let origin = told
            .origin(rune::a11y::NodeId(1), [0., 0.])
            .expect("the field");
        told.walk(told.field(), &mut text, &mut letters);
        for letter in &mut letters {
            (letter[0], letter[1]) = (letter[0] + origin[0], letter[1] + origin[1]);
        }
        (told.text, told.letters) = (text, letters);
        told
    }

    /// Every letter of the drawn blocks the reader is told of lies on that letter.
    fn letters_lie_on_their_letters(&self, told: &Told, at_least: usize) {
        let mut start = 0;
        let mut found = 0;
        for (i, block) in self.editor().blocks().iter().enumerate() {
            let text = block.text();
            let key = format!("{PREFIX}t{i}");
            for (b, c) in text.char_indices() {
                if c.is_whitespace() {
                    continue;
                }
                let n = told.text[..start + b].chars().count();
                let [x, y, w, h] = told.letters[n];
                let at = self.rt.text_offset_at(&key, x + w * 0.25, y + h / 2.);
                if y < 0. || y > 600. || at.is_none() {
                    continue;
                }
                let shown = doc::shown_offset(block, b);
                assert_eq!(at, Some(shown), "{c:?} of {text:?} at {x} {y}");
                found += 1;
            }
            start += text.len() + 1;
        }
        assert!(found >= at_least, "only {found} letters found");
    }
}

const READ: &str = "## A heading\n\nA paragraph with **bold**, `code` and [a link](https://example.com) that goes on long enough to wrap onto a second line of the page, and more.\n\n- first\n  - nested\n\nthen\n\n- [ ] a task\n\n| Name | Owner |\n|---|---|\n| Editor | Finn |\n\n```\nlet\tx = 1;\nnext\n```\n\n---\n\nomega";

#[test]
fn a_reader_is_told_where_each_letter_is_drawn() {
    let mut w = Window::open(READ);
    let mut link = w.reader();
    w.start_of("A heading");
    let told = w.told(&mut link);
    w.letters_lie_on_their_letters(&told, 150);
    // The wrapped paragraph is told on two lines, the cells side by side.
    assert!(told.letter("A paragraph", 0)[1] < told.letter("more.", 0)[1]);
    assert!(told.letter("Finn", 0)[0] > told.letter("Editor", 0)[0] + 100.);
    assert_eq!(told.letter("Finn", 0)[1], told.letter("Editor", 0)[1]);
}

#[test]
fn what_is_told_moves_with_scrolling_and_a_narrow_window() {
    let long = (0..80)
        .map(|n| format!("Line {n} of many."))
        .collect::<Vec<_>>();
    let mut w = Window::open(&long.join("\n\n"));
    let mut link = w.reader();
    w.start_of("Line 0 of many.");
    let before = w.told(&mut link).letter("Line 3", 0);
    w.rt.wheel(450., 300., -200.);
    w.settle();
    assert!(w.scrolled() > 100., "{}", w.scrolled());
    let told = w.told(&mut link);
    assert!(told.letter("Line 3", 0)[1] < before[1] - 100., "{before:?}");
    w.letters_lie_on_their_letters(&told, 100);
    w.rt.set_viewport((420., 600.), 1.);
    let told = w.told(&mut link);
    // The column is some 24px wide: words break between letters and spaces take lines.
    w.letters_lie_on_their_letters(&told, 40);
}

#[test]
fn a_reader_is_told_headings_links_boxes_and_rules() {
    use rune::a11y::Role;
    let mut w = Window::open(READ);
    let mut link = w.reader();
    w.start_of("A heading");
    let told = w.told(&mut link);
    let regions = told.all(Role::Region);
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].label(), Some("The document's text"));
    assert!(
        regions[0]
            .children()
            .iter()
            .any(|&child| told.node(child).role() == Role::MultilineTextInput)
    );
    assert_eq!(told.field().label(), None);
    let headings = told.all(Role::Heading);
    assert_eq!(headings.len(), 1);
    assert_eq!(headings[0].label(), Some("A heading"));
    let links = told.all(Role::Link);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].label(), Some("a link"));
    assert_eq!(links[0].url(), Some("https://example.com"));
    let boxes = told.all(Role::CheckBox);
    assert_eq!(boxes[0].label(), Some("Task item checkbox for a task"));
    assert_eq!(told.all(Role::Splitter).len(), 1);
    assert_eq!(told.all(Role::Table).len(), 1);
    assert_eq!(told.all(Role::List).len(), 3);
    let (x, y) = w.rt.find(&format!("{PREFIX}check0")).unwrap();
    w.click((x, y));
    let told = w.told(&mut link);
    assert_eq!(
        told.all(Role::CheckBox)[0].toggled(),
        Some(rune::a11y::Toggled::True)
    );
}

#[test]
fn what_is_typed_is_a_change_of_the_same_text() {
    let mut w = Window::open("Hello\n\nworld");
    let mut link = w.reader();
    w.start_of("Hello");
    let field = |told: &Told| {
        let role = Role::MultilineTextInput;
        let found = told.tree.nodes.iter().find(|n| n.1.role() == role);
        let found = found.expect("the field");
        (found.0, found.1.value().unwrap_or_default().to_owned())
    };
    use rune::a11y::Role;
    let (id, _) = field(&w.told(&mut link));
    w.write("A ");
    assert_eq!(field(&w.told(&mut link)), (id, "A Hello\nworld".into()));
    w.command('z');
    assert_eq!(field(&w.told(&mut link)), (id, "Hello\nworld".into()));
    w.rt.ime(Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
    let told = w.told(&mut link);
    assert_eq!(field(&told), (id, "にほHello\nworld".into()));
    assert!(told.letter("にほHello", 2)[0] > told.letter("にほHello", 1)[0] + 5.);
    w.rt.ime(Ime::Commit("日本".into()));
    assert_eq!(field(&w.told(&mut link)), (id, "日本Hello\nworld".into()));
    w.board.set_text("paste");
    w.command('v');
    assert_eq!(
        field(&w.told(&mut link)),
        (id, "日本pasteHello\nworld".into())
    );
    w.key_with(Key::Left, shift());
    w.command('b');
    assert_eq!(
        field(&w.told(&mut link)),
        (id, "日本pasteHello\nworld".into())
    );
}

#[test]
fn the_selection_a_reader_is_told_follows_keys_pointer_and_held_pieces() {
    let mut w = Window::open("one\n\n---\n\n| a |\n|---|\n| b |\n\ntwo");
    let mut link = w.reader();
    w.start_of("one");
    let selection = |told: &Told| {
        let sel = told.field().text_selection().expect("a selection");
        let at = |p: rune::a11y::TextPosition| {
            let mut before = 0;
            for &child in told.field().children() {
                if child == p.node {
                    return before + p.character_index;
                }
                before += told.node(child).character_lengths().len();
            }
            panic!("a selection outside the text");
        };
        (at(sel.anchor), at(sel.focus))
    };
    // "one\n" + the rule's empty line + "a\nb\ntwo"
    w.key_with(Key::Right, shift());
    assert_eq!(selection(&w.told(&mut link)), (0, 1));
    let rule = w.block("");
    w.rt.update(|s, _| s.field.editor.pick(rule));
    assert_eq!(selection(&w.told(&mut link)), (4, 4));
    // A picked line is told selected whole.
    w.rt.update(|s, _| s.field.editor.pick(0));
    assert_eq!(selection(&w.told(&mut link)), (0, 3));
    // The caret beside the table: before it, and after it.
    w.rt.update(|s, _| s.field.editor.pick(rule));
    w.key(Key::Right);
    assert!(matches!(
        w.editor().selection().hold,
        Hold::Gap { after: false, .. }
    ));
    assert_eq!(selection(&w.told(&mut link)), (5, 5));
    w.rt.update(|s, _| s.field.set_text("| a |\n|---|\n| b |\n\n---"));
    w.rt.update(|s, _| assert!(s.field.editor.press_beside(0, true)));
    // The gap after the table is the start of the following rule.
    assert_eq!(selection(&w.told(&mut link)), (4, 4));
}

#[test]
fn reader_switches_before_focus_and_during_composition() {
    let mut w = Window::open("Hello");
    let mut link = w.reader();
    assert_eq!(w.told(&mut link).text, "Hello");
    w.start_of("Hello");
    w.rt.ime(Ime::Preedit("にほ".into(), Some((3, 3)), Vec::new()));
    link.deactivate();
    link.service(&mut w.rt, "Window");
    w.settle();
    assert!(w.rt.state.field.reader == doc::Reader::Off);
    link.activate();
    link.service(&mut w.rt, "Window");
    let told = w.told(&mut link);
    assert_eq!(told.text, "にほHello");
    assert_eq!(
        told.field().text_selection().unwrap().focus.character_index,
        1
    );
}

#[test]
fn a_reader_receives_the_measured_letters_after_an_edit() {
    let mut w = Window::open("abc");
    let mut link = w.reader();
    w.start_of("abc");
    w.told(&mut link);
    w.rt.key(KeyEvent {
        key: Key::Text("X".into()),
        mods: Mods::default(),
    });
    // Check updates to a connected reader. A fresh tree can be right even when
    // the reader has only received the temporary zero-width boxes.
    for _ in 0..5 {
        w.clock += 1. / 60.;
        w.rt.frame(w.clock);
        if let Some(update) = link.service(&mut w.rt, "Window")
            && update.nodes.iter().any(|(_, node)| {
                node.value() == Some("Xabc")
                    && node
                        .character_widths()
                        .is_some_and(|w| w.len() == 4 && w.iter().all(|&n| n > 0.))
            })
        {
            return;
        }
    }
    panic!("the reader never got the new letter positions");
}

#[test]
fn a_reader_keeps_only_the_current_layout_and_clicks_reach_the_drawn_words() {
    use rune::a11y::Role;
    let mut w =
        Window::open("## 日本語\n\n- [x] parent\n  - [ ] child\n- [ ] next  \n  line\n\nlast");
    let mut link = w.reader();
    let told = w.told(&mut link);
    let labels: Vec<_> = told
        .all(Role::CheckBox)
        .into_iter()
        .map(|n| n.label().unwrap())
        .collect();
    assert_eq!(
        labels,
        [
            "Task item checkbox for parentchild",
            "Task item checkbox for child",
            "Task item checkbox for nextline"
        ]
    );
    w.start_of("last");
    assert_eq!(w.head(), ("last".into(), 0));
    w.write("several edits");
    assert!(w.rt.state.field.drawn.len() <= w.editor().blocks().len());
    w.rt.update(|s, _| s.field.replace("inserted above\n\nlast"));
    let told = w.told(&mut link);
    w.letters_lie_on_their_letters(&told, 17);
    w.rt.update(|s, _| s.field.set_text("new"));
    let told = w.told(&mut link);
    w.letters_lie_on_their_letters(&told, 3);
    assert_eq!(w.rt.state.field.drawn.len(), 1);
}

#[test]
fn what_is_told_follows_page_zoom_and_widening() {
    let mut w = Window::open(READ);
    let mut link = w.reader();
    w.start_of("A heading");
    for zoom in [1.25, 1.5, 1.] {
        w.rt.update(|s, _| s.zoom = zoom);
        let told = w.told(&mut link);
        w.letters_lie_on_their_letters(&told, 80);
    }
}

/// The time of one key press in a long document: the key, the view, layout and the draw list,
/// but not the graphics card.
///
///     cargo test -p hyperidle-native -- --ignored --nocapture a_key_press_in_a_long_document
#[test]
#[ignore = "a measurement, not a check"]
fn a_key_press_in_a_long_document() {
    const PART: &str = "## A heading\n\nA paragraph with **bold**, *italic*, `code` and [a link](https://example.com) that goes on long enough to wrap onto a second line of the page.\n\n- first\n  - nested\n\nthen\n\n- [ ] a task\n\n| A | B | C |\n|---|---|---|\n| one | two | three |\n\n> a quote\n\n```\nlet x = 1;\n```\n\n";
    let mut long = String::new();
    while long.lines().count() < 5000 {
        long.push_str(PART);
    }
    let row = "| cell | another cell | and a third |\n";
    let table = format!("| A | B | C |\n|---|---|---|\n{}", row.repeat(200));
    for (name, document, reader) in [
        (
            "plain paragraphs",
            "A plain paragraph with a few words.\n\n".repeat(2500),
            false,
        ),
        ("long document", long.clone(), false),
        ("200 row table", table.clone(), false),
        ("long document, read aloud", long, true),
        ("200 row table, read aloud", table, true),
    ] {
        let start = Instant::now();
        let mut w = Window::open(&document);
        let mut link = reader.then(|| w.reader());
        let blocks = w.editor().blocks().len();
        println!(
            "{name}: {} lines, {blocks} blocks, open {:.1} ms",
            document.lines().count(),
            start.elapsed().as_secs_f64() * 1000.
        );
        w.rt.update(|s, tx| s.field.focus(tx));
        w.settle();
        for (place, block) in [("start", 0), ("middle", blocks / 2), ("end", blocks - 2)] {
            let at = Pos::new(block, 0);
            w.rt.state.field.editor.select(at, at);
            w.key(Key::Right);
            let mut times: Vec<f64> = (0..60)
                .map(|n| {
                    let typed = if n % 6 == 5 { " " } else { "a" };
                    let start = Instant::now();
                    w.rt.key(KeyEvent {
                        key: Key::Text(typed.into()),
                        mods: Mods::default(),
                    });
                    w.clock += 1. / 60.;
                    w.rt.frame(w.clock);
                    // With a reader, also the frame that hears where the letters went, and
                    // the tree it is given.
                    if let Some(link) = &mut link {
                        w.clock += 1. / 60.;
                        w.rt.frame(w.clock);
                        link.service(&mut w.rt, "Window");
                    }
                    start.elapsed().as_secs_f64() * 1000.
                })
                .collect();
            times.sort_by(f64::total_cmp);
            println!(
                "  key press at the {place}: median {:.2} ms, 95th {:.2} ms, worst {:.2} ms",
                times[30], times[57], times[59]
            );
            // With a reader the whole text is laid out again for it: told, not held to this.
            assert!(
                reader || times[30] < 8.,
                "{name} at the {place}: {:.2} ms",
                times[30]
            );
        }
    }
}

#[test]
fn paste_stays_in_the_document_that_requested_it() {
    let mut w = Window::open("old");
    w.start_of("old");
    w.board.set_text("copied");
    w.rt.key(KeyEvent {
        key: Key::Command('v'),
        mods: cmd(),
    });
    w.clock += 0.05;
    w.rt.frame(w.clock);
    w.rt.state.field.set_text("new");
    w.settle();
    assert_eq!(w.saved(), "new");
}

#[test]
fn paste_reads_html_with_a_byte_order_mark() {
    for bytes in [
        "\u{feff}<b>été</b>".as_bytes().to_vec(),
        "\u{feff}<b>été</b>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect(),
        "\u{feff}<b>été</b>"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect(),
    ] {
        let mut w = Window::open("");
        w.click(w.middle(""));
        w.board
            .set_content(ClipboardContent::new("été").with_type("text/html", bytes));
        w.command('v');
        assert_eq!(w.saved(), "**été**");
    }
}

#[test]
fn two_rapid_pastes_keep_their_order() {
    let mut w = Window::open("");
    w.click(w.middle(""));
    for text in ["one", "two"] {
        w.board
            .set_content(ClipboardContent::new(text).with_html(format!("<b>{text}</b>")));
        w.rt.key(KeyEvent {
            key: Key::Command('v'),
            mods: cmd(),
        });
        w.clock += 0.05;
        w.rt.frame(w.clock);
    }
    w.settle();
    assert_eq!(w.saved(), "**onetwo**");
}

#[test]
fn keys_after_paste_follow_the_pasted_words() {
    let mut w = Window::open("");
    w.click(w.middle(""));
    w.board.set_text("pasted");
    w.rt.key(KeyEvent {
        key: Key::Command('v'),
        mods: cmd(),
    });
    let next = ["?", "!"].map(|t| Key::Text(t.into()));
    for key in [Key::Backspace, Key::Enter].into_iter().chain(next) {
        let mods = Mods::default();
        w.rt.key(KeyEvent { key, mods });
    }
    w.settle();
    assert_eq!(w.saved(), "paste\n\n?!");
}

#[test]
fn html_can_stand_alone_and_non_text_offers_leave_the_selection_alone() {
    let mut w = Window::open("words");
    w.start_of("words");
    w.command('a');
    for offer in [
        ClipboardContent::new("").with_files(["/tmp/example.txt".into()]),
        ClipboardContent::new("").with_type("image/png", b"image".to_vec()),
        ClipboardContent::new("").with_rtf(r"{\rtf1\b words}"),
    ] {
        w.board.set_content(offer);
        w.command('v');
        assert_eq!(w.saved(), "words");
    }
    w.board
        .set_content(ClipboardContent::new("").with_html("<b>rich</b>"));
    w.command('v');
    assert_eq!(w.saved(), "**rich**");
}

thread_local! {
    static CHECKED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// A checker that answers at once: `sentnce` is wrong.
fn checker(text: &str, answer: crate::spelling::Answer) {
    CHECKED.with_borrow_mut(|c| c.push(text.to_owned()));
    let found = text.match_indices("sentnce");
    answer(found.map(|(i, w)| i..i + w.len()).collect());
}

fn checked() -> Vec<String> {
    CHECKED.with_borrow(Clone::clone)
}

fn spelled(markdown: &str) -> Window {
    CHECKED.with_borrow_mut(Vec::clear);
    let mut window = Window::open(markdown);
    window
        .rt
        .verify_memos(rune::memo::MemoVerifyMode::Strict { every: 1 });
    window.rt.state.field.spelling = Rc::new(RefCell::new(crate::spelling::Spelling::new(checker)));
    window
}

/// How many words are marked under the block holding `text`.
fn marked(window: &Window, text: &str) -> usize {
    let field = &window.rt.state.field;
    let mut spelling = field.spelling.borrow_mut();
    spelling.take(now());
    let i = field
        .editor
        .blocks()
        .iter()
        .position(|b| b.text() == text)
        .unwrap();
    let marks = spelling.block(i, text);
    marks.map_or(0, |marks| marks.len())
}

#[test]
fn only_the_blocks_on_screen_are_checked_once_the_text_has_the_focus() {
    let long: String = (0..2000).map(|n| format!("line {n} sentnce\n\n")).collect();
    let mut window = spelled(&long);
    assert!(checked().is_empty());
    window.start_of("line 0 sentnce");
    let first = checked();
    assert!(first.contains(&"line 0 sentnce".to_owned()));
    assert!(first.len() < 100, "{} blocks were checked", first.len());
    assert_eq!(marked(&window, "line 0 sentnce"), 1);
    // Moving the caret and drawing again asks nothing new.
    window.key(Key::Right);
    assert_eq!(checked(), first);
}

#[test]
fn what_is_typed_is_checked_after_a_space_and_keeps_the_marks_before_it() {
    let mut window = spelled("a sentnce\n\nomega");
    window.start_of("omega");
    window.write("sentnce ");
    assert!(checked().contains(&"sentnce omega".to_owned()));
    assert_eq!(marked(&window, "sentnce omega"), 1);
    assert_eq!(marked(&window, "a sentnce"), 1);
    // A new line: the first half keeps its mark, and both are checked.
    window.key(Key::Enter);
    assert_eq!(marked(&window, "sentnce "), 1);
    assert_eq!(marked(&window, "omega"), 0);
}

#[test]
fn checklist_spelling_follows_the_item_with_the_caret() {
    let mut w = spelled("start\n\n- [ ] a sentnce\n  - [x] nested sentnce\n\nend sentnce");
    w.start_of("start");
    assert!(checked().contains(&"end sentnce".to_owned()));
    assert!(
        !checked()
            .iter()
            .any(|s| s.starts_with("a ") || s.starts_with("nested"))
    );
    w.start_of("nested sentnce");
    assert!(checked().contains(&"nested sentnce".to_owned()));
    assert!(!checked().contains(&"a sentnce".to_owned()));
}

#[test]
fn leaving_the_field_mid_word_waits_for_focus_again() {
    let mut w = spelled("a sentnce");
    w.start_of("a sentnce");
    w.write("mistke");
    w.click(w.rt.find("elsewhere").unwrap());
    let mut s = w.rt.state.field.spelling.borrow_mut();
    s.take(now() + 2.);
    s.block(0, &w.editor().blocks()[0].text());
    assert!(!checked().contains(&"mistkea sentnce".to_owned()));
    drop(s);
    w.start_of("mistkea sentnce");
    let mut s = w.rt.state.field.spelling.borrow_mut();
    s.take(now() + 2.);
    s.block(0, "mistkea sentnce");
    assert!(checked().contains(&"mistkea sentnce".to_owned()));
}

#[test]
fn a_space_on_the_next_line_releases_both_words() {
    let mut w = spelled("hello");
    w.start_of("hello");
    w.key_with(Key::Right, cmd());
    w.write(" sentnce");
    w.key(Key::Enter);
    assert!(!checked().contains(&"hello sentnce".to_owned()));
    w.write("x");
    assert!(!checked().contains(&"hello sentnce".to_owned()));
    w.write(" ");
    assert!(checked().contains(&"hello sentnce".to_owned()));
}

/// Where a press of the recording lands: on the `n`th rule, table or line, or just outside it.
fn spot(w: &Window, step: &[Value]) -> Option<(f32, f32)> {
    let (kind, n) = (step[0].as_str()?, step[1].as_u64()? as usize);
    let blocks = w.editor().blocks();
    let table = |i: usize| blocks[i].path.iter().find(|f| matches!(f, Frame::Table(_)));
    let (mark, i) = match kind {
        "rule" => (
            'r',
            (0..blocks.len())
                .filter(|&i| blocks[i].kind == Kind::Rule)
                .nth(n)?,
        ),
        "table" => {
            let firsts = (0..blocks.len())
                .filter(|&i| table(i).is_some() && (i == 0 || table(i - 1) != table(i)));
            ('g', { firsts }.nth(n)?)
        }
        "p" => (
            't',
            (0..blocks.len())
                .filter(|&i| blocks[i].kind != Kind::Rule)
                .nth(n)?,
        ),
        _ => return None,
    };
    let key = format!("{PREFIX}{mark}{i}");
    let found = w.rt.elements().into_iter().find(|e| {
        let name = e.key.as_deref().and_then(|k| k.rsplit('/').next());
        name == Some(&key)
    })?;
    let [mut x, mut y, mut width, mut height] = found.rect;
    // The old line's box holds the room a top piece has around its text.
    if kind == "p" && blocks[i].path.is_empty() {
        (x, y, width, height) = (x - 8., y - 2., width + 16., height + 4.);
    }
    let side = step[2].as_str()?;
    // Left of a piece of the document itself is its margin, which is not this test's.
    if side == "before" && blocks[i].path.is_empty() {
        return None;
    }
    let y = match side {
        "above" => y - 3.,
        "below" => y + height + 3.,
        _ => y + (height / 2.).min(15.),
    };
    let x = if side == "before" {
        x - 4.
    } else {
        x + (width / 2.).min(100.)
    };
    Some((x, y))
}

#[test]
fn picked_cells_tell_of_the_words_of_the_cell_the_drag_ended_in() {
    let mut w = Window::open("| Editor | Finn |\n|---|---|\n| Timeline | Maya |");
    let (from, to) = (w.middle("Editor"), w.middle("Maya"));
    w.drag(from, to);
    assert_eq!(w.editor().selection().hold, Hold::Cells);
    let maya = w.block("Maya");
    assert_eq!(
        w.rt.state.told,
        Some((Pos::new(maya, 0), Pos::new(maya, 4)))
    );
}

fn drop_line(w: &Window) -> bool {
    w.rt.elements().iter().any(|e| {
        e.key
            .as_deref()
            .is_some_and(|k| k.ends_with(doc::DROP_LINE))
    })
}

#[test]
fn a_dragged_rule_shows_where_it_would_land() {
    let mut w = Window::open("ab\n\n---\n\ncd\n\nef");
    let rule = w.rt.elements().into_iter().find(|e| {
        e.key.as_deref().and_then(|k| k.rsplit('/').next()) == Some(format!("{PREFIX}r1").as_str())
    });
    let [x, y, width, height] = rule.expect("the rule").rect;
    let on = (x + width / 2., y + height / 2.);
    w.click(on);
    w.rt.state.field.pressed.0 = -100.;
    w.rt.pointer_down(on.0, on.1);
    w.settle();
    assert!(!drop_line(&w));
    let to = w.middle("ef");
    w.rt.pointer_move(to.0, to.1);
    w.settle();
    assert!(drop_line(&w));
    w.rt.pointer_up(to.0, to.1);
    w.settle();
    assert!(!drop_line(&w));
    assert_ne!(w.saved(), "ab\n\n---\n\ncd\n\nef");
}

#[test]
fn a_rule_drag_stops_at_escape_replacement_or_release_outside() {
    for reason in ["replace", "escape", "outside"] {
        let doc = "ab\n\n---\n\ncd\n\nef";
        let mut w = Window::open(doc);
        let rule = spot(&w, &[json!("rule"), json!(0), json!("on")]).unwrap();
        let to = spot(&w, &[json!("p"), json!(2), json!("on")]).unwrap();
        w.click(rule);
        w.rt.state.field.pressed.0 = -100.;
        w.rt.pointer_down(rule.0, rule.1);
        w.settle();
        w.rt.pointer_move(to.0, to.1);
        w.settle();
        assert!(drop_line(&w));
        if reason == "outside" {
            w.rt.pointer_move(-20., to.1);
            w.settle();
            assert!(!drop_line(&w));
            w.rt.pointer_up(-20., to.1);
        } else {
            if reason == "replace" {
                w.rt.update(|s, _| s.field.replace("new"));
            } else {
                w.key(Key::Escape);
            }
            w.settle();
            assert!(!drop_line(&w));
            w.rt.pointer_up(to.0, to.1);
        }
        w.settle();
        assert_eq!(w.saved(), if reason == "replace" { "new" } else { doc });
    }
}

#[test]
fn a_drag_from_the_handle_picks_text_from_the_blocks_start() {
    let mut w = Window::open("alpha beta\n\ngamma");
    let handle =
        w.rt.elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some("⠿"))
            .expect("the handle");
    let [x, y, width, height] = handle.rect;
    let at = (x + width / 2., y + height / 2.);
    w.click(w.middle("gamma"));
    w.click(at);
    assert_eq!(w.editor().selection().head, Pos::new(0, 0));
    let to = w.middle("alpha beta");
    w.drag(at, to);
    let sel = w.editor().selection();
    assert_eq!(sel.anchor, Pos::new(0, 0));
    assert!(sel.head.offset > 0 && sel.head.block == 0, "{sel:?}");
}

/// Beside the text stand the margin's waiting comments: the old page takes a drag let go over
/// one to the end of the line at that height, and tells of the words.
#[test]
fn a_drag_let_go_beside_the_text_ends_at_that_lines_end() {
    let mut w = Window::open("alpha beta gamma\n\nlast line");
    let from = w.left_of("alpha beta gamma");
    let (_, y) = w.middle("last line");
    w.drag(from, (890., y));
    let sel = w.editor().selection();
    assert_eq!(sel.head, Pos::new(1, 9));
    assert_eq!(w.rt.state.told, Some((sel.anchor, sel.head)));
}

/// The selection as the recording writes it.
fn picked(editor: &Editor) -> Value {
    let sel = editor.selection();
    let i = sel.head.block;
    let block = &editor.blocks()[i];
    match sel.hold {
        // The runner compares picked cells by what they save.
        Hold::Cells => json!(["cells"]),
        Hold::Gap { depth, after } => json!(["gap", i + usize::from(after), depth]),
        Hold::Node(depth) => {
            let name = match (block.path.get(depth), &block.kind) {
                (Some(Frame::Quote(_)), _) => "blockquote",
                (Some(_), _) => "listItem",
                (None, Kind::Rule) => "horizontalRule",
                (None, Kind::Heading(_)) => "heading",
                (None, Kind::Code(_)) => "codeBlock",
                (None, Kind::Paragraph) => "paragraph",
            };
            json!(["node", name, i])
        }
        Hold::Text => {
            let at = |p: Pos| {
                let text = editor.blocks()[p.block].text();
                json!([p.block, text[..p.offset].chars().count()])
            };
            json!(["text", at(sel.anchor), at(sel.head)])
        }
    }
}

/// One recorded key, such as `Meta+Shift+b`.
fn recorded_key(w: &mut Window, name: &str) {
    let mut parts: Vec<&str> = name.split('+').collect();
    let last = parts.pop().unwrap();
    let mods = Mods {
        cmd: parts.contains(&"Meta"),
        shift: parts.contains(&"Shift"),
        alt: parts.contains(&"Alt"),
        ctrl: parts.contains(&"Control"),
        ..Mods::default()
    };
    let key = match last {
        "ArrowLeft" => Key::Left,
        "ArrowRight" => Key::Right,
        "ArrowUp" => Key::Up,
        "ArrowDown" => Key::Down,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "Enter" => Key::Enter,
        "Escape" => Key::Escape,
        "Tab" => Key::Tab,
        letter if mods.cmd => Key::Command(letter.chars().next().unwrap()),
        letter => Key::Text(letter.into()),
    };
    w.key_with(key, mods);
}

fn bar(button: &str) -> Format {
    match button {
        "heading" => Format::Heading(2),
        "list" => Format::List,
        "checklist" => Format::Checklist,
        "table" => Format::Table,
        "quote" => Format::Quote,
        "code" => Format::Code,
        "bold" => Format::Bold,
        "italic" => Format::Italic,
        other => panic!("button {other}"),
    }
}

fn hold(w: &mut Window, mods: Mods) {
    w.rt.physical_key_input_with_modifier(rune::PhysicalInput::Modifiers(mods), None, None, None);
}

/// The cases that still differ, each with its reason.
const DIFFER: &[&str] = &[
    // A quote that holds only two rules: the old browser takes a press between them as one
    // before the first.
    "quotetwo 1 Delete",
    "quotetwo 1 typed two",
    "quotetwo 1 a rule typed",
    "quotetwo 1 Enter",
    "quotetwo 1 Meta+Enter",
    "quotetwo 1 table",
    "quotetwo 1 mention",
    "quotetwo 1 slash",
    "quotetwo 1 paste",
    // A drag let go just under a paragraph that a rule or table follows: Chrome goes back to
    // the line's start.
    "rule drag p 0 on to p 0 below",
    "rule drag p 0 below to p 0 below",
    "table drag p 0 on to p 0 below",
    "table drag p 0 below to p 0 below",
    "table drag p 5 on to p 0 below",
    // A document that begins and ends with a rule: where Chrome puts a drag's ends there
    // follows from nothing here.
    "ends drag p 0 below to p 1 on",
    "ends drag rule 0 on to p 0 on",
    "ends drag rule 0 on to p 0 below",
    "ends drag rule 0 on to rule 0 on",
    "ends drag rule 0 on to p 1 on",
    "ends drag rule 0 above to p 0 below",
    "ends drag rule 0 above to p 1 on",
    "ends drag rule 0 below to rule 0 on",
    "ends drag rule 0 below to p 1 on",
    // Cells picked by keys: ⌘↑ moves nothing there, though it does after a drag.
    "cells: by shift-right Meta+Up",
];

/// Every recorded case that presses with the mouse, in the window: the same selection and the
/// same text as the old editor's.
#[test]
fn presses_beside_rules_and_tables_do_what_the_old_editor_does() {
    // STEP_CASES=<file> runs another recording.
    let file = std::env::var("STEP_CASES").ok();
    let recorded = match &file {
        Some(file) => std::fs::read_to_string(file).unwrap(),
        None => include_str!("../../../crates/editor/tests/data/steps.json").to_owned(),
    };
    let cases: Vec<Value> = serde_json::from_str(&recorded).unwrap();
    let (mut run, mut gone, mut wrong) = (0, 0, Vec::new());
    // What another recording's cases end as here, for tools/parity/random-editor.mjs.
    let mut here_all = Vec::new();
    let state = |w: &mut Window| {
        let out = w.saved();
        let (done, undone) = w.rt.state.field.editor.depths();
        json!([out, done, undone])
    };
    'cases: for case in &cases {
        let steps = case["steps"].as_array().unwrap();
        // Another recording runs whole, and starts each case with a known word killed.
        let text =
            case["sel"].is_array() && !case["name"].as_str().unwrap().starts_with("beside: ");
        if file.is_none() && !text && !steps.iter().any(|s| s[0] == "press" || s[0] == "drag") {
            continue;
        }
        let mut field = Field::default();
        if file.is_some() {
            field.set_text("zz");
            field.editor.select(Pos::new(0, 2), Pos::new(0, 2));
            field.editor.kill(Pos::new(0, 0));
        }
        field.set_text(case["in"].as_str().unwrap());
        let mut w = Window::of(app_of(field));
        let (mut left, mut parted, mut history) = (false, false, Vec::new());
        for step in steps {
            match step[0].as_str().unwrap() {
                // A caret, or with two places a selection.
                "at" | "sel" => {
                    let place = |w: &Window, n: &Value, chars: &Value| {
                        let blocks = w.editor().blocks();
                        let mut lines = (0..blocks.len()).filter(|&i| blocks[i].kind != Kind::Rule);
                        let i = lines.nth(n.as_u64()? as usize)?;
                        let text = blocks[i].text();
                        let chars = chars.as_u64()? as usize;
                        let offset = text.char_indices().nth(chars).map_or(text.len(), |c| c.0);
                        Some(Pos::new(i, offset))
                    };
                    let from = place(&w, &step[1], &step[2]);
                    let to = match step[0] == "sel" {
                        true => place(&w, &step[3], &step[4]),
                        false => from,
                    };
                    let Some(from) = from else {
                        // The old editor had this place: the documents had already parted.
                        parted = true;
                        if file.is_some() {
                            break;
                        }
                        run += 1;
                        let name = case["name"].as_str().unwrap();
                        wrong.push(format!("{name}: old place {step} is not here"));
                        continue 'cases;
                    };
                    // The recorder's selection with an end that is nowhere reaches the start.
                    let to = to.unwrap_or(Pos::new(0, 0));
                    let at = w.rect(from.block);
                    w.click((at[0] + 1., at[1] + 4.));
                    // A click misses a block below the window.
                    w.rt.update(|_, tx| tx.focus(super::KEY, false));
                    w.rt.state.field.editor.select(from, to);
                    w.settle();
                }
                "press" => {
                    let Some(at) = spot(&w, &step.as_array().unwrap()[1..]) else {
                        continue 'cases;
                    };
                    let held = step.get(4).map(|m| Mods {
                        cmd: m == "Meta",
                        shift: m == "Shift",
                        ..Default::default()
                    });
                    if let Some(mods) = held {
                        hold(&mut w, mods);
                    }
                    w.click(at);
                    if held.is_some() {
                        hold(&mut w, Mods::default());
                    }
                }
                "drag" => {
                    let ends = [&step[1], &step[2]].map(|end| spot(&w, end.as_array().unwrap()));
                    let [Some(from), Some(to)] = ends else {
                        continue 'cases;
                    };
                    // In five moves, as the recorder's mouse.
                    let to = (to.0 + 30., to.1);
                    w.rt.state.field.pressed.0 = -100.;
                    w.rt.pointer_down(from.0, from.1);
                    w.settle();
                    let moves = 5;
                    for n in 1..=moves {
                        let part = |a: f32, b: f32| a + (b - a) * n as f32 / moves as f32;
                        w.rt.pointer_move(part(from.0, to.0), part(from.1, to.1));
                        w.settle();
                    }
                    w.rt.pointer_up(to.0, to.1);
                    w.settle();
                }
                "triple" => {
                    let Some(at) = spot(&w, &step.as_array().unwrap()[1..]) else {
                        continue 'cases;
                    };
                    w.click(at);
                    w.press(at);
                    w.press(at);
                }
                "select_all" => recorded_key(&mut w, "Meta+a"),
                // The page's own buttons and rows, and a paste that brings its own data: none
                // touches the Mac's clipboard.
                "link" | "paste" | "pick" => {
                    let (verb, value) = (step[0].as_str().unwrap(), step[1].as_str().unwrap());
                    w.rt.update(|s, _| {
                        let editor = &mut s.field.editor;
                        match verb {
                            "link" => editor.set_link(value),
                            "paste" => editor.paste_clip(Clip {
                                text: value,
                                html: step[2].as_str(),
                                ..Clip::default()
                            }),
                            _ if value.starts_with('@') => {
                                let head = editor.selection().head;
                                let text = editor.blocks()[head.block].text();
                                let from = text[..head.offset].rfind('@').unwrap_or(0);
                                editor.take_mention(from, &value[1..]);
                            }
                            _ => editor.take_block(bar(value)),
                        }
                    });
                    w.rt.update(|_, tx| tx.focus(super::KEY, false));
                    w.settle();
                }
                "clip" => {
                    let letter = if step[1] == "cut" { "Meta+x" } else { "Meta+c" };
                    recorded_key(&mut w, letter);
                    if let Some(old) = case["copied"][0].as_str() {
                        // Nothing copied is an empty record.
                        let here = w.board.text().map_or_else(String::new, |t| t.to_string());
                        if here != old {
                            let name = &case["name"];
                            wrong.push(format!("{name}: copied old {old:?} here {here:?}"));
                        }
                    }
                }
                "key" => recorded_key(&mut w, step[1].as_str().unwrap()),
                "type" => w.write(step[1].as_str().unwrap()),
                // A button of the format bar, which is the page's.
                "format" => {
                    let button = step[1].as_str().unwrap();
                    if button == "mention" {
                        w.rt.update(|s, _| s.field.editor.mention());
                    } else {
                        let format = bar(button);
                        w.rt.update(|s, _| s.field.editor.format(format));
                    }
                    // The bar hands the text its keys back, as `add_format` does.
                    w.rt.update(|_, tx| tx.focus(super::KEY, false));
                    w.settle();
                }
                _ => continue 'cases,
            }
            if file.is_some() && step[1].as_str().is_some_and(|k| k.ends_with("+z")) {
                history.push(state(&mut w));
            }
            // Tab moved on to the page: a whole run ends there, as what follows is the page's.
            // A task's box is in the text too: the old run goes on from it.
            let in_text = w.rt.state.field.focused
                || w.rt
                    .elements()
                    .iter()
                    .any(|e| e.focused && e.key.as_deref().is_some_and(|k| k.contains("-check")));
            if file.is_some() && step[0] == "key" && !in_text {
                left = true;
                break;
            }
        }
        let name = case["name"].as_str().unwrap();
        run += 1;
        gone += usize::from(left);
        let here = picked(w.editor());
        if file.is_some() {
            let now = state(&mut w);
            here_all.push(
                json!({"name": name, "out": now[0], "sel": here, "parted": parted, "left": left,
                "history": history, "depth": [now[1], now[2]]}),
            );
        }
        // A place outside the text is nowhere a caret can be.
        // Cells picked together are the table's own selection, compared by what it does.
        let outside = case["sel"][1][0].as_i64() == Some(-1)
            || matches!(case["sel"][0].as_str(), Some("cells" | "all"));
        // What the window alone runs: the copy's other form and the button shown pressed.
        if case["name"].as_str().unwrap().starts_with("cells: ") {
            if let Some(old) = case["copied"][1].as_str().filter(|h| !h.is_empty()) {
                let content = w.board.content();
                let here = content.as_ref().and_then(|c| c.html()).unwrap_or_default();
                if here.strip_prefix("<meta charset='utf-8'>") != Some(old) {
                    wrong.push(format!("{name}: copied old {old:?} here {here:?}"));
                }
            }
            let here = w.editor().active().map(|a| format!("{a:?}").to_lowercase());
            if let Some(pressed) = case.get("pressed")
                && here.as_deref() != pressed.as_str()
                && !DIFFER.contains(&name)
            {
                wrong.push(format!("{name}: pressed old {pressed} here {here:?}"));
            }
        }
        let saved = w.saved();
        let why = if saved != case["out"].as_str().unwrap() {
            Some(format!("old {:?} here {saved:?}", case["out"]))
        } else if !outside && case["sel"].is_array() && here != case["sel"] {
            Some(format!("selection old {} here {here}", case["sel"]))
        } else {
            None
        };
        let known = std::env::var("NODIFFER").is_err()
            && file.is_none()
            && DIFFER.contains(&name.strip_prefix("beside: ").unwrap_or(name));
        let why = why.map(|why| match left && file.is_some() {
            true => format!("{why} (focus left the text)"),
            false => why,
        });
        match why {
            Some(why) if !known => wrong.push(format!("{name}: {why}")),
            None if known => wrong.push(format!("{name}: no longer differs")),
            _ => {}
        }
    }
    assert!(file.is_some() || run > 100, "{run}");
    if let Some(file) = &file {
        std::fs::write(format!("{file}.here"), json!(here_all).to_string()).unwrap();
        println!("{gone} of {run} left the text");
        // The random runner classifies differences itself. A failed test still means a failed run.
        if std::env::var_os("STEP_REPORT").is_some() {
            assert_eq!(run, cases.len(), "incomplete native recording");
            return;
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {run}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn an_arrow_to_another_row_starts_at_the_first_letter_in_the_same_column() {
    let mut w = Window::open("| ab | cd |\n|---|---|\n| ef | gh |");
    w.start_of("cd");
    w.key(Key::Right);
    w.key(Key::Down);
    assert_eq!(w.head(), ("gh".into(), 0));
    w.key(Key::Right);
    w.key(Key::Up);
    assert_eq!(w.head(), ("cd".into(), 0));
}

#[test]
fn composing_beside_a_rule_and_over_it() {
    for gap in [false, true] {
        let mut w = Window::open("---\n\nafter");
        let rule = spot(&w, &[json!("rule"), json!(0), json!("on")]).unwrap();
        w.click(rule);
        if gap {
            w.key(Key::Left);
        }
        w.rt.ime(Ime::Preedit("´".into(), Some((2, 2)), Vec::new()));
        w.settle();
        w.rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
        w.rt.ime(Ime::Commit("é".into()));
        w.settle();
        assert_eq!(
            w.saved(),
            if gap {
                "é\n\n---\n\nafter"
            } else {
                "é\n\nafter"
            }
        );
    }
}

#[test]
fn a_space_has_the_same_place_for_the_reader_pointer_and_copy() {
    let mut w = Window::open("**one** [two three](https://example.com) four");
    let mut link = w.reader();
    let words = "one two three four";
    w.start_of(words);
    let told = w.told(&mut link);
    assert_eq!(told.text, words);
    for (at, _) in words.match_indices(' ') {
        let [x, y, width, height] = told.letter(words, at);
        assert!(width > 0.);
        let point = (x + width / 4., y + height / 2.);
        w.click(point);
        assert_eq!(w.head().1, at);
        w.press(point);
        assert_eq!(w.selected(), (at, at + 1));
        w.command('c');
        assert_eq!(w.board.text().as_deref().map(String::as_str), Some(" "));
    }
}

#[test]
fn tab_visits_the_nested_box_in_a_quote_once_even_after_undo() {
    let mut w = Window::open("Start\n\n> - [ ] outer\n>   - [ ] inner\n> - [ ] last");
    w.start_of("Start");
    w.write("x");
    w.key(Key::Tab);
    w.command('z');
    w.key(Key::Tab);
    w.key(Key::Text(" ".into()));
    assert!(w.saved().contains("[x] inner"), "{}", w.saved());
    assert!(!w.saved().contains("xStart"));
}

#[test]
fn tab_reaches_a_task_pasted_in_a_table_cell() {
    let mut w = Window::open("Start\n\n| A | B |\n| --- | --- |\n| cc | d |");
    w.start_of("cc");
    w.key(Key::Right);
    w.board.set_content(ClipboardContent::new("plain").with_html(
        "<ul data-type='taskList'><li data-type='taskItem' data-checked='true'><p>yes</p></li><li data-type='taskItem' data-checked='false'><p>no</p></li></ul>",
    ));
    w.command('v');
    w.start_of("Start");
    w.key(Key::Tab);
    let focused = |w: &Window| {
        w.rt.elements()
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.key)
    };
    assert_eq!(focused(&w), Some(format!("{PREFIX}check0")));
    w.key(Key::Text(" ".into()));
    assert_eq!(focused(&w).as_deref(), Some(KEY));
}
