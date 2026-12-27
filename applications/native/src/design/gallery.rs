//! Every token on one page, for development: `hyperidle-native --gallery`, with Rune's
//! `--snap`, `--theme dark` and `--size`. `tools/parity/gallery` draws the same page from the
//! old css; a section added here gets one there. Where CSS sizes a box around its border, the
//! border needs `border_layout()`.

use super::compose;
use super::content::{self, Msg, Place};
use super::controls::{self, Css, Kind, Size};
use super::graph::{Arrow, Branch, Way, graph};
use super::icons::{self, Format, Thing};
use super::marks::{self, AvatarSize, Chip, Dot, Face, Need, NeedBox, Node, NodeMark};
use super::surfaces::{self, Dialog};
use super::{FONT_MONO, FONT_UI, Look, Theme, apply, theme};
use rune::{
    BackdropBlur, Color, Curve, Cx, Easing, El, PopupMenu, ScrollSpec, Shadow, TextEdit, TextStyle,
    Tx, col, el, row, text,
};
use std::{collections::HashMap, f32::consts::PI, path::PathBuf};

pub(super) struct Gallery {
    pub look: Look,
    pub profile: PathBuf,
    pub fields: Fields,
}

/// What the pictured fields hold.
pub(super) struct Fields {
    empty: TextEdit,
    filled: TextEdit,
    time: TextEdit,
    one: TextEdit,
    grown: TextEdit,
    row: TextEdit,
    place: TextEdit,
    placed: TextEdit,
    reason: TextEdit,
    reasoned: TextEdit,
    link: TextEdit,
    pub(super) page: super::gallery_page::Fields,
}

impl Default for Fields {
    fn default() -> Fields {
        Fields {
            empty: TextEdit::default(),
            filled: TextEdit::new("Ada Lovelace"),
            time: TextEdit::new("08:00"),
            one: TextEdit::default(),
            grown: TextEdit::new("A first line.\nA second line.\nA third line, and the box grows."),
            row: TextEdit::default(),
            place: TextEdit::default(),
            placed: TextEdit::default(),
            reason: TextEdit::default(),
            reasoned: TextEdit::new(
                "The numbers on the second page are from last year, so the totals do not add up.",
            ),
            link: TextEdit::default(),
            page: Default::default(),
        }
    }
}

const SECTIONS: &[(&str, fn() -> El)] = &[
    ("Colours", colours),
    ("Spacing", spacing),
    ("Shape", shape),
    ("Elevation", elevation),
    ("Glass and scrim", glass),
    ("Motion", motion),
    ("Type", type_styles),
    ("Weights", weights),
];

#[cfg(debug_assertions)]
pub fn run(args: &[std::ffi::OsString]) {
    let state = Gallery {
        look: Look::default(),
        profile: PathBuf::new(),
        fields: Fields::default(),
    };
    rune::App::new(rune::AppSpec {
        fonts: super::FONTS,
        families: (FONT_UI, FONT_MONO),
        ..rune::AppSpec::without_init("HyperIdle gallery", (1200., 900.), view)
    })
    .with_state(state)
    .font_smoothing(super::SMOOTHING)
    .args(args.iter().map(|a| a.to_string_lossy().into_owned()))
    .run();
}

pub(super) fn view(state: &Gallery, cx: &mut Cx<Gallery>) -> El {
    let t = apply(
        state.look,
        cx.system_dark(),
        cx.system_reduced_transparency(),
    );
    controls::defaults(cx, t);
    let looks = row()
        .gap(t.sp_2)
        .children(Look::ALL.map(|look| choice(t, look, look == state.look)));
    col()
        .w_full()
        .h_full()
        .fill(t.canvas)
        .scroll(ScrollSpec::default())
        .padding(t.sp_6)
        .gap(t.sp_6)
        .child(looks)
        .children(SECTIONS.iter().map(|(title, content)| {
            col()
                .gap(t.sp_3)
                .child(text(*title).font(t.t_title))
                .child(content())
        }))
        .child(
            col()
                .gap(t.sp_3)
                .child(text("Controls").font(t.t_title))
                .child(control_states(t, &state.fields)),
        )
        .child(
            col()
                .gap(t.sp_3)
                .child(text("Marks").font(t.t_title))
                .child(mark_states(t)),
        )
        .child(
            col()
                .gap(t.sp_3)
                .child(text("Surfaces").font(t.t_title))
                .child(surface_states(t, &state.fields)),
        )
        .child(
            col()
                .gap(t.sp_3)
                .child(text("Content").font(t.t_title))
                .child(content_states(t)),
        )
        .child(
            col()
                .gap(t.sp_3)
                .child(text("Page").font(t.t_title))
                .child(super::gallery_page::states(&state.fields.page)),
        )
        .child(
            col()
                .gap(t.sp_3)
                .child(text("Sidebar").font(t.t_title))
                .child(super::gallery_nav::states()),
        )
}

const RICH: &str = "Went with **Your first bill**, *for now*, see `proration.ts` and [the page](https://x.co/p). @Maya Chen, sign in under [Agent programs](/people/me).\n\nTwo things:\n- one **bold** `code` item\n- a second item that is long enough to go on to a second line in a narrow box, so the indent shows\n> said so, *quietly*, in a quote that also goes on to a second line when the box is narrow\nAfter the quote: ***a** b*, **`x`**, 😀 Zürich 路.";
const LONG: &str = "Supercalifragilisticexpialidocious_proration_engine_configuration_value and [a link](https://example.com/a/very/long/path/that/keeps/going?with=query&and=more) after `an_extremely_long_code_word_that_cannot_break_anywhere_at_all`";

/// Formatted text, messages, the cards, the loop and made things, keyed for the pictures.
fn content_states(t: Theme) -> El {
    let none = |_: &mut Gallery, _: &mut Tx| {};
    let follow = |_: &mut Gallery, _: &str, _: &mut Tx| {};
    let said = |key: &str, words: &str| {
        content::rich_text(key, words, &["@Maya Chen"], t.t_lead, t.ink_2, follow)
    };
    let shown = |key: &'static str, width: f32, children: Vec<El>| {
        col().key(key).w(width).fill(t.canvas).children(children)
    };
    let rich = |key: &'static str, width: f32, words: &str| {
        shown(key, width, vec![content::prose(said(key, words))])
    };
    let claude = || Msg {
        face: Face::Claude,
        who: "CL",
        name: "Claude for Ada",
        about: "review",
        at: "12:04",
    };
    let finn = |name: &'static str| Msg {
        face: Face::Person,
        who: "FO",
        name,
        about: "",
        at: "09:10",
    };
    let msg = shown(
        "c-msg",
        560.,
        vec![content::msg(
            "c-said",
            claude(),
            Some(none),
            [content::prose(
                said("c-said-1", "I split the bill in two.")
                    .into_iter()
                    .chain(said("c-said-2", "The second half is **pro rata**.")),
            )],
        )],
    );
    let msg_plain = shown(
        "c-msg-plain",
        560.,
        vec![content::msg(
            "c-plain",
            finn("Finn Olsen"),
            None::<fn(&mut Gallery, &mut Tx)>,
            [content::prose([content::msg_gone()])],
        )],
    );
    let msg_narrow = shown(
        "c-msg-narrow",
        260.,
        vec![content::msg(
            "c-long",
            finn("Finnegan Olsen-Haraldsdottir the Third"),
            Some(none),
            [content::prose(said(
                "c-long-1",
                "A narrow window, so the words go on to more lines.",
            ))],
        )],
    );
    let event = shown(
        "c-event",
        560.,
        vec![content::event("Ada added Finn Olsen · 09:12")],
    );
    let question = |answered: bool| {
        let opt = |key: &str, label: &str, pressed: bool, by: Option<&str>| {
            content::opt(key, label, pressed, answered, by).on_press(none)
        };
        let prefix = if answered { "c-done" } else { "c-opt" };
        content::card([
            content::card_head([if answered {
                marks::chip(Chip::Quiet, "Answered")
            } else {
                marks::chip(Chip::Flag, "Needs input")
            }]),
            content::card_question("Which plan should the first bill use?"),
            content::card_why(content::rich_text(
                prefix,
                "Both are built. **Monthly** is what the page says today.\n- it can change later",
                &[],
                t.t_body,
                t.ink_2,
                follow,
            )),
            content::card_opts([
                opt(&format!("{prefix}-a"), "Monthly", false, None),
                opt(
                    &format!("{prefix}-b"),
                    "Yearly",
                    true,
                    answered.then_some("Finn Olsen"),
                ),
                opt(
                    &format!("{prefix}-c"),
                    "Ask the three customers who are on the old plan first",
                    false,
                    None,
                ),
            ]),
        ])
    };
    let narrow_card = content::card([
        content::card_question(
            "A question whose words are Supercalifragilisticexpialidocious_and_more",
        ),
        content::card_opts([content::opt(
            "c-narrow-a",
            "A long answer that does not wrap",
            true,
            false,
            Some("someone with a long name"),
        )]),
    ]);
    let review = |theirs: bool, title: &str, owner: Vec<El>, parts: Vec<El>, foot: Vec<El>| {
        let kind = marks::chip(Chip::Quiet, "Review");
        let mut all = vec![content::review_head(kind, title, owner)];
        all.extend(parts);
        all.push(content::review_foot(foot));
        content::review(theirs, all)
    };
    let told = || {
        vec![
            marks::avatar(Face::Person, "FO", AvatarSize::Message),
            content::review_note("Finn Olsen · told 09:10"),
        ]
    };
    let first = "The totals on page two now come from the same rows as the summary, so they agree.";
    let reviews = content::reviews([
        review(
            false,
            "First bill page",
            vec![marks::chip(Chip::Flag, "Needs review")],
            vec![
                content::review_first(first),
                content::review_meta("3 files changed"),
                content::review_thumb(el().h(100.).fill(t.surface)),
            ],
            vec![controls::accent("c-look", "Look at it").on_press(none)],
        ),
        review(
            true,
            "Proration",
            told(),
            vec![content::review_first(first)],
            vec![
                controls::button_in_words("c-look-theirs", "Look at it").on_press(none),
                content::review_note("Needs review by Finn"),
            ],
        ),
        review(
            true,
            "Trial length",
            vec![marks::chip(Chip::Quiet, "Approved")],
            vec![content::review_body([marks::meta(
                "What a review's body holds.",
            )])],
            vec![
                controls::button_in_words("c-look-done", "Look at it").on_press(none),
                content::review_note("Ship it."),
            ],
        ),
    ]);
    let narrow_review = content::reviews([review(
        false,
        "A review with a title long enough to wrap",
        told(),
        vec![content::review_first(first)],
        vec![controls::accent("c-look-narrow", "Look at it").on_press(none)],
    )]);
    let session = content::session([
        "read layers/billing/proration.ts",
        "ran npm run test — 214 passed",
        "a line so long that it has to go on to the next one, as the log of a run often does",
    ]);
    let row = |json: &str| crate::local::json(json).unwrap();
    let why = [
        r#"{"kind":"decision","what":"Which plan the first bill uses","state":"waiting","why":"asked Ada"}"#,
        r#"{"kind":"decision","what":"Bill monthly","state":"made","why":"Ada, in the thread"}"#,
        r#"{"kind":"assumption","what":"Trials are 14 days","state":"held","why":"read in the settings"}"#,
        r#"{"kind":"assumption","what":"Nobody pays yearly","state":"broke","why":"one customer does, found in the export of last month's payments"}"#,
        r#"{"kind":"assumption","what":"Cards only","state":"open","why":"will ask"}"#,
    ]
    .map(|json| content::to_reason(&row(json)));
    let done = [
        r#"{"what":"The totals match the rows","by":"check","state":"met","how":"billing test 39faec7d-0251-4f7a-b1c2-9876543210ab passes"}"#,
        r#"{"what":"The page fits a narrow window","by":"check","state":"failed","how":"screenshots at two widths"}"#,
        r#"{"what":"The words read well","by":"review","state":"open","how":"Finn reads it"}"#,
        r#"{"what":"Nothing else changed","by":"check","state":"open","how":"the diff"}"#,
    ]
    .map(|json| content::to_close(&row(json)));
    let app = r#"<title>Trial calculator</title><meta name="description" content="Seats and plan to a monthly price">"#;
    let made = vec![
        content::app_card("c-app", app, true).on_press(none),
        content::app_card("c-app-bare", "<p>hi</p>", true).on_press(none),
        content::made_card("c-made-app", "Price calculator", true, app).on_press(none),
        content::made_card(
            "c-made-doc",
            "Launch note",
            false,
            "# What changes on Monday\nMore.",
        )
        .on_press(none),
    ];
    let made_narrow = vec![
        content::made_card(
            "c-made-long",
            "A document with a very long title that has to wrap",
            false,
            "And a first line that is long as well, so the card grows downwards.",
        )
        .on_press(none),
    ];
    let pane = |key: &'static str, width: f32, title: &str, body: El| {
        col().key(key).size(width, 220.).child(content::app_pane(
            title,
            [
                controls::tool(format!("{key}-open"), "Open as a page", false),
                controls::tool(format!("{key}-close"), "Close", false),
            ],
            body,
        ))
    };

    let parts = [
        rich("c-rich", 560., RICH),
        rich("c-rich-narrow", 300., RICH),
        rich("c-rich-long", 300., LONG),
        msg,
        msg_plain,
        msg_narrow,
        event,
        shown("c-card", 640., vec![question(false)]),
        shown("c-card-answered", 640., vec![question(true)]),
        shown("c-card-narrow", 300., vec![narrow_card]),
        shown("c-reviews", 640., vec![reviews]),
        shown("c-reviews-narrow", 340., vec![narrow_review]),
        shown("c-session", 640., vec![session]),
        shown("c-loop", 760., vec![content::reasons(Place::Task, &why)]),
        shown(
            "c-loop-closes",
            760.,
            vec![content::closes(Place::Task, "Done when", &done)],
        ),
        shown(
            "c-loop-review",
            340.,
            vec![content::closes(Place::Review, "How this closes", &done)],
        ),
        shown("c-made", 640., made),
        shown("c-made-narrow", 280., made_narrow),
        pane(
            "c-pane",
            420.,
            "Trial calculator",
            content::app_pane_none("“Launch note” is a document, not an app."),
        ),
        pane(
            "c-pane-failed",
            360.,
            "An app with a title too long for the pane's head",
            surfaces::failed("failed", "This app", crate::load::NO_REASON, false, none),
        ),
    ];
    col().gap(t.sp_4).items_start().children(parts)
}

const OPTIONS: [&str; 3] = ["day", "week", "month"];

/// Every control, at rest, on and disabled. Each has a key for the pictures of the states
/// that need a pointer or a keyboard.
fn control_states(t: Theme, fields: &Fields) -> El {
    let line = || row().gap(t.sp_3).items_start();
    let buttons = |prefix: &str, off: bool| {
        line().children(
            [
                (Kind::Plain, "plain", "Button"),
                (Kind::Accent, "accent", "Approve"),
                (Kind::Huddle, "huddle", "Huddle"),
                (Kind::Leave, "leave", "Leave"),
            ]
            .map(|(kind, name, words)| {
                controls::btn(kind, Size::Normal, format!("{prefix}-{name}"), words).off(off)
            }),
        )
    };
    let heights = line()
        .child(controls::btn(Kind::Plain, Size::Small, "c-small", "Small"))
        .child(controls::btn(
            Kind::Accent,
            Size::Small,
            "c-small-accent",
            "Save",
        ))
        .child(controls::btn(
            Kind::Accent,
            Size::Composer,
            "c-composer",
            "Send",
        ))
        .child(controls::record("c-record", "Record", false))
        .child(controls::record("c-record-on", "Stop", true))
        .child(controls::btn(
            Kind::Plain,
            Size::Row,
            "c-row-btn",
            "In a row",
        ))
        .child(controls::btn(
            Kind::Accent,
            Size::Change,
            "c-change",
            "Apply",
        ));
    let tools = line()
        .child(controls::tool("c-tool", "Use", false))
        .child(controls::tool("c-tool-on", "Comment", true));
    let seg = controls::seg("Mode").children([
        controls::seg_button("c-seg", "find", false),
        controls::seg_button("c-seg-on", "ask", true),
        controls::seg_button("c-seg-last", "both", false),
    ]);
    let chips = controls::chips().children([
        controls::chip("c-chip", "Monday", false),
        controls::chip("c-chip-on", "Tuesday", true),
        controls::chip("c-chip-last", "Wednesday", false),
    ]);
    let switches = line()
        .child(controls::fact_switch("c-switch", "Mentions of you", false))
        .child(controls::fact_switch("c-switch-on", "Replies to you", true));
    let inputs = col()
        .w(320.)
        .gap(t.sp_2)
        .items_start()
        .child(
            controls::input(&fields.empty, "c-in", "Search people or teams")
                .on_edit(|s: &mut Gallery| &mut s.fields.empty),
        )
        .child(
            controls::input(&fields.filled, "c-in-filled", "Name")
                .on_edit(|s: &mut Gallery| &mut s.fields.filled),
        )
        .child(
            controls::time(&fields.time, "c-time", "Time")
                .on_edit(|s: &mut Gallery| &mut s.fields.time),
        )
        .child(
            controls::select("c-select", "How often", "week", &OPTIONS).on_press(
                |_: &mut Gallery, tx: &mut Tx| {
                    tx.popup_menu(
                        PopupMenu::picker(OPTIONS.map(|o| (o, o)), "week"),
                        "c-select",
                        |_: &mut Gallery, _, _| {},
                    )
                },
            ),
        )
        .child(
            controls::in_row()
                .child(
                    controls::input(&fields.row, "c-row-in", "Add a person")
                        .on_edit(|s: &mut Gallery| &mut s.fields.row),
                )
                .child(controls::btn(Kind::Plain, Size::Row, "c-row-add", "Add")),
        )
        .child(controls::growing(
            &fields.one,
            "c-grow-one",
            "Reply",
            true,
            |f| f.on_edit(|s: &mut Gallery| &mut s.fields.one),
        ))
        .child(controls::growing(
            &fields.grown,
            "c-grow",
            "Say what is wrong",
            false,
            |f| f.on_edit(|s: &mut Gallery| &mut s.fields.grown),
        ));
    let field = col().w(480.).child(controls::field(
        "Tell me when",
        [
            controls::select("c-field-select", "When", "day", &OPTIONS),
            marks::meta("Things that happen count anywhere you can see."),
        ],
    ));
    let words = line()
        .child(controls::link("c-link", "Show all 12"))
        .child(controls::kbd("Tab"))
        .child(controls::kbd("esc"))
        .child(controls::code("npm run test"));
    let select = text("Select these words to see the highlight.")
        .key("c-text")
        .font(t.t_body)
        .self_start()
        .select_text();
    col()
        .key("controls")
        .gap(t.sp_4)
        .items_start()
        .child(buttons("c-btn", false))
        .child(buttons("c-off", true))
        .child(heights)
        .child(tools)
        .child(seg)
        .child(chips)
        .child(switches)
        .child(inputs)
        .child(field)
        .child(words)
        .child(select)
}

/// Every icon and small mark, keyed for the pictures.
fn mark_states(t: Theme) -> El {
    let line = || row().gap(t.sp_3).items_start();
    let keyed = |key: &'static str, mark: El| row().key(key).self_start().child(mark);
    let needs = line().children(
        [
            ("m-need-input", Need::Input, NeedBox::Plain),
            ("m-need-review", Need::Review, NeedBox::Plain),
            ("m-need-row", Need::Input, NeedBox::Row),
            ("m-need-att", Need::Review, NeedBox::Attached),
            ("m-need-inside-input", Need::Input, NeedBox::Inside),
            ("m-need-inside-review", Need::Review, NeedBox::Inside),
        ]
        .map(|(key, kind, place)| keyed(key, marks::need(kind, place))),
    );
    let formats = line().children(
        [
            ("m-heading", Format::Heading),
            ("m-list", Format::List),
            ("m-checklist", Format::Checklist),
            ("m-table", Format::Table),
            ("m-quote", Format::Quote),
            ("m-code", Format::Code),
            ("m-bold", Format::Bold),
            ("m-italic", Format::Italic),
            ("m-link", Format::Link),
            ("m-mention", Format::Mention),
        ]
        .map(|(key, kind)| keyed(key, icons::format(kind))),
    );
    let others = line().children(
        [
            ("m-chevron", icons::chevron()),
            ("m-bubble", icons::bubble()),
            ("m-team", icons::team()),
            ("m-document", icons::document()),
            ("m-archive", icons::archive()),
            ("m-bell", icons::bell()),
            ("m-thing-document", icons::thing(Thing::Document)),
            ("m-thing-app", icons::thing(Thing::App)),
            ("m-thing-question", icons::thing(Thing::Question)),
            ("m-thing-review", icons::thing(Thing::Review)),
            ("m-wait", icons::wait()),
        ]
        .map(|(key, mark)| keyed(key, mark)),
    );
    let chips = line()
        .child(keyed("m-meta", marks::meta("Ada · 09:12")))
        .child(keyed("m-chip", marks::chip(Chip::Plain, "Plain")))
        .child(keyed(
            "m-chip-flag",
            marks::chip(Chip::Flag, "Needs review"),
        ))
        .child(keyed("m-chip-quiet", marks::chip(Chip::Quiet, "Thread")))
        .child(keyed("m-chip-app", marks::chip(Chip::App, "App")))
        .child(marks::chip_button("m-chip-button", "Document"));
    let run = |name, program| marks::Sender {
        name,
        run: true,
        program: Some(program),
        ..marks::Sender::default()
    };
    let people = HashMap::from([
        (
            "person",
            marks::Sender {
                name: "Finn Olsen",
                human: true,
                ..marks::Sender::default()
            },
        ),
        ("claude", run("Claude for Finn", "claude")),
        ("codex", run("Codex for Finn", "codex")),
        ("other", run("Gemini for Finn", "gemini")),
    ]);
    let ids = ["person", "claude", "codex", "other"];
    let look = marks::sender_looks(&ids, &people, "person");
    let avatars = line().children(
        [
            ("26", AvatarSize::Message),
            ("22", AvatarSize::Small),
            ("40", AvatarSize::Title),
        ]
        .into_iter()
        .flat_map(|(side, size)| {
            ids.map(|id| {
                let sender = look(id);
                row()
                    .key(format!("m-{id}-{side}"))
                    .self_start()
                    .child(marks::avatar(sender.face, &sender.who, size))
            })
        }),
    );
    let dots = line().children(
        [
            ("m-dot", Dot::Plain),
            ("m-dot-live", Dot::Live),
            ("m-dot-wait", Dot::Wait),
            ("m-dot-done", Dot::Done),
        ]
        .map(|(key, kind)| keyed(key, marks::dot(kind))),
    );
    let pins = line().children(
        [
            ("m-pin-mine", marks::Pin::Mine, "1"),
            ("m-pin-agent", marks::Pin::Agent, "A"),
            ("m-pin-done", marks::Pin::Done, "2"),
        ]
        .map(|(key, kind, mark)| keyed(key, marks::pin_face(row(), kind, mark))),
    );
    let nodes = [
        (
            "n-open",
            Node {
                title: "Write the launch note",
                words: "Ada · to do",
                pressed: Some(false),
                ..Node::default()
            },
        ),
        (
            "n-running",
            Node {
                mark: NodeMark::Running("AL"),
                title: "Draft the pricing page and check every number on it",
                words: "Claude is on it · 2 docs",
                pressed: Some(false),
                ..Node::default()
            },
        ),
        (
            "n-need",
            Node {
                mark: NodeMark::Need(Need::Input),
                title: "Pick the plan names",
                words: "Needs input",
                pressed: Some(false),
                inside: &[(Need::Input, 2), (Need::Review, 1)],
                away: &["after Write the launch note", "Publish comes after"],
                hidden: Some(3),
                ..Node::default()
            },
        ),
        (
            "n-head",
            Node {
                mark: NodeMark::Half,
                title: "Launch",
                words: "2 of 5 done",
                head: true,
                pressed: Some(false),
                hidden: Some(5),
                ..Node::default()
            },
        ),
        (
            "n-done",
            Node {
                mark: NodeMark::Done,
                title: "Choose the colours",
                words: "Done",
                done: true,
                pressed: Some(false),
                ..Node::default()
            },
        ),
        (
            "n-stopped",
            Node {
                mark: NodeMark::Stopped,
                title: "Old landing page",
                words: "Stopped",
                pressed: Some(false),
                ..Node::default()
            },
        ),
        (
            "n-path",
            Node {
                mark: NodeMark::Half,
                title: "Website",
                words: "1 of 3 done",
                head: true,
                path: true,
                pressed: Some(false),
                ..Node::default()
            },
        ),
        (
            "n-pressed",
            Node {
                title: "Write the launch note",
                words: "Ada · to do",
                pressed: Some(true),
                ..Node::default()
            },
        ),
        (
            "n-more",
            Node {
                mark: NodeMark::Done,
                title: "4 earlier, done",
                words: "Show them",
                more: true,
                ..Node::default()
            },
        ),
    ];
    let nodes = col()
        .w(320.) // app.css .st-kids
        .gap(t.sp_2)
        .children(nodes.map(|(key, node)| marks::node(key, node)));
    col()
        .key("marks")
        .gap(t.sp_4)
        .items_start()
        .child(needs)
        .child(formats)
        .child(others)
        .child(chips)
        .child(avatars)
        .child(dots)
        .child(pins)
        .child(nodes)
        .child(graph_states())
}

/// Parts that wait for one another: straight down where nothing is between, a curve to a part.
fn graph_states() -> El {
    let part = |key: &str, mark, title, words| {
        let node = Node {
            mark,
            title,
            words,
            done: matches!(mark, NodeMark::Done),
            pressed: Some(false),
            ..Node::default()
        };
        Branch {
            key: key.to_owned(),
            chip: marks::node(key, node),
            kids: vec![],
        }
    };
    let wait = |from: &str, to: &str, way, open| Arrow {
        from: from.into(),
        to: to.into(),
        way,
        open,
    };
    let price = part("g-price", NodeMark::Done, "Set the price", "Done");
    let mut page = part("g-page", NodeMark::Half, "Build the page", "1 of 2 done");
    page.kids = vec![
        part("g-copy", NodeMark::Open, "Write the words", "to do"),
        part("g-check", NodeMark::Open, "Check the numbers", "to do"),
    ];
    let waits = vec![
        wait("g-price", "g-page", Way::Down, false),
        wait("g-page", "g-check", Way::Right, true),
    ];
    col()
        .key("m-graph")
        .w(700.)
        .child(graph(false, vec![price, page], waits))
}

fn choice(t: Theme, look: Look, chosen: bool) -> El {
    let (fill, edge) = if chosen {
        (t.accent_soft, t.accent)
    } else {
        (t.surface, t.line_strong)
    };
    row()
        .key(look.label())
        .role("button")
        .label(look.label())
        .focusable(true)
        .h(30.)
        .px(t.sp_3)
        .items_center()
        .radius(t.r_sm)
        .border(t.line_w, edge)
        .border_layout()
        .fill(fill)
        .child(text(look.label()).font(t.t_label))
        .on_press(move |s: &mut Gallery, tx: &mut Tx| {
            s.look = look;
            look.save(&s.profile);
            tx.set_color_scheme(look.scheme());
        })
}

/// A token's name, small.
fn name(t: Theme, words: &'static str) -> El {
    text(words).font(t.t_data).color(t.ink_2)
}

fn colours() -> El {
    let t = theme();
    let all: [(&str, Color); 27] = [
        ("canvas", t.canvas),
        ("surface", t.surface),
        ("sunk", t.sunk),
        ("ink", t.ink),
        ("ink-2", t.ink_2),
        ("ink-3", t.ink_3),
        ("line", t.line),
        ("line-strong", t.line_strong),
        ("accent", t.accent),
        ("accent-soft", t.accent_soft),
        ("accent-edge", t.accent_edge),
        ("need", t.need),
        ("need-wash", t.need_wash),
        ("need-edge", t.need_edge),
        ("hit", t.hit),
        ("live", t.live),
        ("wait", t.wait),
        ("mark", t.mark),
        ("mark-line", t.mark_line),
        ("diff-out", t.diff_out),
        ("diff-out-ink", t.diff_out_ink),
        ("diff-in", t.diff_in),
        ("diff-in-ink", t.diff_in_ink),
        ("scrim", t.scrim),
        ("glass", t.glass),
        ("glass-edge", t.glass_edge),
        ("glass-hi", t.glass_hi),
    ];
    col().gap(t.sp_3).children(all.chunks(7).map(|line| {
        row().gap(t.sp_3).children(line.iter().map(|&(words, c)| {
            col()
                .w(152.)
                .gap(t.sp_1)
                .child(
                    el().size(152., 44.)
                        .radius(t.r_sm)
                        .fill(c)
                        .border(t.line_w, t.line),
                )
                .child(name(t, words))
        }))
    }))
}

fn spacing() -> El {
    let t = theme();
    let all = [
        ("sp-1", t.sp_1),
        ("sp-2", t.sp_2),
        ("sp-3", t.sp_3),
        ("sp-4", t.sp_4),
        ("sp-5", t.sp_5),
        ("sp-6", t.sp_6),
        ("sp-7", t.sp_7),
        ("sp-8", t.sp_8),
        ("sp-9", t.sp_9),
    ];
    col().gap(t.sp_1).children(all.map(|(words, width)| {
        row()
            .h(20.)
            .gap(t.sp_3)
            .items_center()
            .child(name(t, words).w(60.))
            .child(el().size(width, 8.).fill(t.accent))
    }))
}

fn shape() -> El {
    let t = theme();
    let square = |words, radius| {
        col()
            .gap(t.sp_1)
            .child(
                el().size(64., 64.)
                    .radius(radius)
                    .fill(t.surface)
                    .border(t.line_w, t.line_strong),
            )
            .child(name(t, words))
    };
    col()
        .gap(t.sp_3)
        .child(
            row()
                .gap(t.sp_5)
                .child(square("r-sm", t.r_sm))
                .child(square("r", t.r))
                .child(square("r-lg", t.r_lg)),
        )
        .child(
            col()
                .gap(t.sp_1)
                .child(el().size(t.w_queue, 8.).fill(t.line_strong))
                .child(name(t, "w-queue")),
        )
        .child(
            col()
                .gap(t.sp_1)
                .child(
                    col()
                        .w(t.measure(t.t_body))
                        .padding(t.sp_2)
                        .border(t.line_w, t.line).border_layout()
                        .child(
                            text("A line of reading is never wider than the measure, so that the eye finds the start of the next one without losing its place.")
                                .font(t.t_body)
                                .wrap(),
                        ),
                )
                .child(name(t, "w-measure")),
        )
}

fn card(t: Theme, words: &'static str, layers: &[Shadow]) -> El {
    let card = col()
        .size(200., 80.)
        .radius(t.r)
        .fill(t.surface)
        .items_center()
        .justify_center()
        .child(text(words).font(t.t_meta));
    layers.iter().fold(card, |card, &s| card.box_shadow(s))
}

fn elevation() -> El {
    let t = theme();
    row()
        .gap(t.sp_7)
        .pb(t.sp_7)
        .child(card(t, "sh-1", &t.sh_1))
        .child(card(t, "sh-2", &t.sh_2))
        .child(card(t, "sh-3", &t.sh_3))
}

fn glass() -> El {
    let t = theme();
    let stripes = [t.accent, t.need, t.wait, t.ink, t.diff_out_ink, t.live];
    // As the old app's floating surfaces: a lit top edge over the glass, blurred behind.
    let pane = col()
        .size(240., 90.)
        .absolute(40., 20.)
        .padding(t.sp_3)
        .radius(t.r_lg)
        .fill(t.glass)
        .border(t.line_w, t.glass_edge)
        .child(text("glass, blur, edge, hi").font(t.t_label));
    let pane = t.sh_3.iter().fold(pane, |pane, &s| pane.box_shadow(s));
    let pane = match t.glass_blur {
        Some((sigma, saturate)) => pane.backdrop_blur(BackdropBlur::new(sigma).saturate(saturate)),
        None => pane,
    };
    let hi = el()
        .size(240., 90.)
        .absolute(40., 20.)
        .radius(t.r_lg)
        .linear_gradient(PI, [(0., t.glass_hi), (2. / 90., t.glass_hi.alpha(0.))]);
    el().size(560., 130.)
        .children(stripes.into_iter().enumerate().map(|(i, c)| {
            el().size(24., 130.)
                .absolute(16. + 52. * i as f32, 0.)
                .fill(c)
        }))
        .child(pane)
        .child(hi)
        .child(el().size(200., 130.).absolute(340., 0.).fill(t.surface))
        .child(
            col()
                .size(200., 130.)
                .absolute(340., 0.)
                .padding(t.sp_3)
                .fill(t.scrim)
                .child(text("scrim").font(t.t_label)),
        )
}

fn motion() -> El {
    let t = theme();
    let [a, b, c, d] = t.ease;
    let tap = Curve::tween(t.dur_tap, Easing::cubic(a, b, c, d));
    row()
        .gap(t.sp_4)
        .items_center()
        .child(
            row()
                .key("tap")
                .h(36.)
                .px(t.sp_4)
                .items_center()
                .radius(t.r_sm)
                .border(t.line_w, t.line_strong)
                .border_layout()
                .fill(t.surface)
                .hover_fill(t.accent_soft)
                .hover_motion(tap, tap)
                .child(text("Point here").font(t.t_strong)),
        )
        .child(text("dur-tap 120ms, ease cubic-bezier(0.2, 0, 0, 1)").font(t.t_data))
}

const SAMPLE: &str = "Sphinx of black quartz, judge my vow 0123456789";

fn sample(t: Theme, words: &'static str, style: TextStyle) -> El {
    row()
        .gap(t.sp_4)
        .items_center()
        .child(name(t, words).w(100.))
        .child(text(SAMPLE).font(style))
}

fn type_styles() -> El {
    let t = theme();
    let all = [
        ("t-title", t.t_title),
        ("t-lead", t.t_lead),
        ("t-body", t.t_body),
        ("t-strong", t.t_strong),
        ("t-label", t.t_label),
        ("t-meta", t.t_meta),
        ("t-metric", t.t_metric),
        ("t-data", t.t_data),
    ];
    col()
        .gap(t.sp_2)
        .children(all.map(|(words, style)| sample(t, words, style)))
        .child(text(FONT_UI).font(t.t_meta).color(t.ink_3))
        .child(text(FONT_MONO).font(t.t_data).color(t.ink_3))
}

fn weights() -> El {
    let t = theme();
    let all = [
        ("400", 400.),
        ("500", 500.),
        ("550", 550.),
        ("600", 600.),
        ("700", 700.),
    ];
    col()
        .gap(t.sp_2)
        .children(all.map(|(words, weight)| sample(t, words, TextStyle::new(15., weight).lh(24.))))
}

/// A patch of page with text and colour on it, for what floats over it to blur.
fn stage(
    t: Theme,
    key: &str,
    width: f32,
    height: f32,
    floating: impl IntoIterator<Item = El>,
) -> El {
    let stripes = [t.accent, t.need, t.wait, t.diff_out_ink];
    let lines = (height / t.t_body.line_height).ceil() as usize;
    el().key(key.to_owned())
        .size(width, height)
        .fill(t.canvas)
        .clip_x()
        .clip_y()
        .children((0..12).map(|i| {
            el().size(24., height)
                .absolute(20. + 96. * i as f32, 0.)
                .fill(stripes[i % stripes.len()])
        }))
        .child(col().absolute(0., 0.).children((0..lines).map(|_| {
            text("Behind the glass there is text that the blur softens. ".repeat(3))
                .font(t.t_body)
                .color(t.ink)
        })))
        .children(floating)
}

/// For what is not glass: a bare patch of page.
fn patch(t: Theme, key: &str, width: f32, height: f32, inner: El) -> El {
    el().key(key.to_owned())
        .size(width, height)
        .fill(t.canvas)
        .child(inner)
}

/// Everything that floats, keyed for the pictures.
fn surface_states(t: Theme, fields: &Fields) -> El {
    let none = |_: &mut Gallery, _: &mut Tx| {};
    let team_rows = [
        ("All teams", "12 tasks", true),
        ("Design", "4 tasks", false),
        (
            "A team with a very long name that has to go on to a second line",
            "1 task",
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (name, count, on))| {
        surfaces::menu_row(format!("s-team-{i}"), on, name, count).on_press(none)
    });
    let team = col()
        .size(280., 36.)
        .child(surfaces::menu("Work of one team", None, team_rows));
    let audiences = [
        ("Everyone", "all agents get it", false),
        ("Design", "agents marked Design", true),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (name, what, on))| {
        surfaces::menu_row(format!("s-for-{i}"), on, name, what).on_press(none)
    });
    let note = col()
        .px(t.sp_3)
        .py(t.sp_2)
        .border_sides([t.line_w, 0., 0., 0.], t.line)
        .border_layout()
        .child(
            text("Which agents get it as they work. People can read every document either way.")
                .font(t.t_meta)
                .color(t.ink_3)
                .wrap(),
        );
    let audience = col().size(200., 26.).child(surfaces::menu(
        "Who this document is for",
        Some(340.), // app.css .for-menu
        audiences.chain([note]),
    ));

    let dialog = |field: &str, problem: Option<&'static str>| {
        // Two fields on one edit would take each other's focus.
        let (edit, bind): (&TextEdit, fn(El) -> El) = if problem.is_none() {
            (&fields.place, |f| {
                f.on_edit(|s: &mut Gallery| &mut s.fields.place)
            })
        } else {
            (&fields.placed, |f| {
                f.on_edit(|s: &mut Gallery| &mut s.fields.placed)
            })
        };
        let body = vec![controls::field(
            "Where",
            [
                bind(controls::input(edit, field, "A folder or a repository")),
                marks::meta("The folder the plugin is in."),
            ],
        )];
        surfaces::dialog(
            Dialog {
                title: "Add a plugin",
                sub: "Its agents, skills and pages join the team it is added for.",
                done: "Add",
                aside: Some(surfaces::quiet("s-quiet", "Remove this plugin")),
                problem,
                body,
            },
            none,
            none,
        )
    };

    let reason = |edit: &TextEdit, bind: fn(El) -> El| {
        col().size(480., 40.).child(surfaces::reject(
            edit,
            "Ada",
            surfaces::REASON_HEIGHT,
            bind,
            |_: &mut Gallery, _, _: &mut Tx| {},
            none,
            none,
        ))
    };

    let people = [
        (
            Face::Claude,
            "CL",
            "Claude for Ada",
            "Writes and checks pages",
            "2 tasks",
        ),
        (Face::Person, "FO", "Finn Olsen", "Design", "free"),
        (
            Face::Codex,
            "CX",
            "Codex for Finn with a very long name",
            "Reviews everything that is about to leave the house, twice",
            "11 tasks",
        ),
    ];
    let rows = |prefix: &'static str| {
        people
            .iter()
            .enumerate()
            .map(move |(i, &(face, who, name, what, load))| {
                let mark = marks::avatar(face, who, AvatarSize::Message);
                surfaces::picker_row(format!("{prefix}-{i}"), i == 1, mark, name, what, load)
                    .on_press(none)
            })
    };

    let contents = |words: &'static str| {
        col()
            .padding(t.sp_4)
            .child(text(words).font(t.t_body).color(t.ink).wrap())
    };
    let squares = (0..10).map(|_| el().size(26., 26.).radius(t.r_sm).fill(t.sunk));
    let link = surfaces::doc_link_box(
        compose::link_field(&fields.link, "s-link-field")
            .on_edit(|s: &mut Gallery| &mut s.fields.link),
    );
    let act = |key: &str, label: &str| {
        controls::btn(Kind::Accent, Size::Small, key, label).on_press(none)
    };

    let stages = [
        stage(t, "s-menu", 320., 220., [team.absolute(20., 8.)]),
        stage(t, "s-for", 380., 220., [audience.absolute(20., 8.)]),
        stage(t, "s-dialog", 900., 560., [dialog("s-dialog-where", None)]),
        stage(
            t,
            "s-dialog-problem",
            900.,
            560.,
            [dialog(
                "s-dialog-where-2",
                Some("No plugin was found in that folder."),
            )],
        ),
        stage(
            t,
            "s-reject",
            520.,
            380.,
            [reason(&fields.reason, |f| {
                f.on_edit(|s: &mut Gallery| &mut s.fields.reason)
            })
            .absolute(20., 8.)],
        ),
        stage(
            t,
            "s-reject-filled",
            520.,
            380.,
            [reason(&fields.reasoned, |f| {
                f.on_edit(|s: &mut Gallery| &mut s.fields.reasoned)
            })
            .key("s-reject-said")
            .absolute(20., 8.)],
        ),
        stage(
            t,
            "s-picker",
            420.,
            300.,
            [col().w(380.).absolute(20., 20.).child(surfaces::picker(
                "Hand off",
                rows("s-who"),
                Some(("hand off", "keep it")),
                false,
            ))],
        ),
        stage(
            t,
            "s-picker-inline",
            500.,
            260.,
            [col().w(460.).absolute(20., 20.).child(surfaces::picker(
                "Mention",
                rows("s-at"),
                None,
                true,
            ))],
        ),
        stage(
            t,
            "s-pal",
            900.,
            300.,
            [surfaces::palette(
                [contents("What the palette holds.")],
                none,
            )],
        ),
        stage(
            t,
            "s-notes",
            640.,
            180.,
            [col()
                .size(240., 180.)
                .absolute(0., 0.)
                .child(surfaces::notes([contents("What the notifications hold.")]))],
        ),
        stage(
            t,
            "s-pop",
            360.,
            140.,
            [surfaces::pop(30., 20., [contents("What a pin holds.")])],
        ),
        stage(
            t,
            "s-icons",
            300.,
            120.,
            [col().absolute(0., 0.).child(surfaces::icon_pick(squares))],
        ),
        stage(t, "s-link", 420., 140., [link]),
        patch(
            t,
            "s-hint",
            760.,
            90.,
            col().w(720.).absolute(20., 20.).child(surfaces::hint(
                "Ada has no instructions yet. They are a document: who it is and how it should work.",
                [act("s-hint-act", "Write its instructions")],
            )),
        ),
        patch(
            t,
            "s-hint-skip",
            460.,
            140.,
            col().w(420.).absolute(20., 20.).child(surfaces::hint(
                "A shorter window, so the words go on to more lines and the buttons stay whole.",
                [
                    act("s-hint-set", "Set it up"),
                    surfaces::hint_skip("s-hint-skip-it", "Not now").on_press(none),
                ],
            )),
        ),
        patch(
            t,
            "s-failed",
            460.,
            80.,
            col().absolute(20., 12.).child(surfaces::failed(
                "failed",
                "This task",
                crate::load::NO_REASON,
                false,
                none,
            )),
        ),
        patch(
            t,
            "s-failed-tried",
            460.,
            80.,
            col().absolute(20., 12.).child(surfaces::failed(
                "failed",
                "This document",
                "It was deleted.",
                true,
                none,
            )),
        ),
    ];
    col()
        .key("s-all")
        .gap(t.sp_4)
        .items_start()
        .children(stages)
}
