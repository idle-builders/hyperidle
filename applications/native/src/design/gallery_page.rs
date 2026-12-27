//! The gallery's page parts, keyed `p-…` for the pictures: the frame, titles, the info box,
//! rows, format bars and message boxes. `tools/parity/gallery/gallery.js` draws the same.

use super::compose::{self, CHAT_FORMATS, DOC_FORMATS, MessageBox};
use super::controls::{self, Css, Kind, Size};
use super::gallery::Gallery;
use super::icons::Format;
use super::marks::{self, AvatarSize, Chip, Face};
use super::page::{self, Run};
use super::{Theme, theme};
use rune::{El, TextEdit, Tx, col, el};

/// What the pictured message boxes hold.
pub(super) struct Fields {
    empty: TextEdit,
    filled: TextEdit,
    tall: TextEdit,
    long: TextEdit,
}

impl Default for Fields {
    fn default() -> Fields {
        Fields {
            empty: TextEdit::default(),
            filled: TextEdit::new("@Ada can you look at this?"),
            tall: TextEdit::new(
                (1..=9)
                    .map(|line| format!("Line {line}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            long: TextEdit::new(format!(
                "{WORD} then ordinary words that go on to a second line of the box."
            )),
        }
    }
}

const WORD: &str = "Supercalifragilisticexpialidocious_proration_engine_configuration_value";
const WHAT: &str = "Writes and checks pages, keeps the numbers right and asks when unsure";

fn none(_: &mut Gallery, _: &mut Tx) {}

fn shown(t: Theme, key: &str, width: f32, parts: impl IntoIterator<Item = El>) -> El {
    col()
        .key(key.to_owned())
        .w(width)
        .fill(t.canvas)
        .children(parts)
}

fn chip_kind(kind: &str) -> El {
    marks::chip(Chip::Quiet, kind)
}

fn face(face: Face, who: &str) -> El {
    marks::avatar(face, who, AvatarSize::Message)
}

fn info_box() -> El {
    let small =
        |key: &str, label: &str, kind| controls::btn(kind, Size::Small, key, label).on_press(none);
    page::tbox(
        "About this task",
        [
            page::tbox_head("Draft the pricing page", "Claude is on it"),
            page::tbox_acts([
                small("p-act", "Following", Kind::Plain),
                small("p-act-go", "Start", Kind::Accent),
                small("p-act-hold", "Put on hold", Kind::Plain),
                small("p-act-stop", "Stop task", Kind::Plain),
            ]),
            page::tbox_facts([
                page::fact("Asked by Ada Lovelace yesterday"),
                page::fact_path("/Users/ada/projects/a-very-long-folder-name/pricing-page"),
                page::fact_with(
                    "Came from",
                    page::tbox_link("p-link", "Thread · Plan names and what they cost")
                        .on_press(none),
                ),
            ]),
            page::tbox_sec([
                page::tbox_title("Documents", "2 open"),
                page::pair_go(
                    "p-go",
                    "Instructions, skills and memory",
                    Some("3 documents"),
                )
                .on_press(none),
                page::pair("Plain fact", Some("and why it matters"), true),
                page::pair(
                    "Folder not linked",
                    Some("something that is not there"),
                    false,
                ),
                controls::link("p-more", "Show 2 more, made while working on its parts")
                    .on_press(none),
            ]),
            page::tbox_sec([
                page::tbox_title("Plugins", "ready-made agents and skills"),
                page::none("No plugin yet."),
                controls::link("p-add", "Add a plugin").on_press(none),
            ]),
            page::tbox_sec([
                page::tbox_title("Runs", ""),
                page::tbox_session("Claude for Ada", Run::Notes("Running"), Some("2m ago")),
                page::tbox_session(
                    "Codex for Finn",
                    Run::Failure("The build failed."),
                    Some("1h ago"),
                ),
                page::tbox_session("Claude for Ada", Run::Notes("Wrote the first draft."), None),
                page::tbox_session("Claude for Ada", Run::Empty("Ended"), Some("3d ago")),
            ]),
        ],
    )
}

fn framed(t: Theme, key: &str, width: f32, height: f32) -> El {
    let main = page::column([
        page::page_title("Pricing page"),
        page::stand(None, "Claude is writing the first draft."),
        rune::text("A page is a column of what there is to read, with the info box beside it.")
            .font(t.t_lead)
            .color(t.ink)
            .max_w(page::MEASURE)
            .wrap(),
        page::section_head("Parts", "2 of 5 done"),
        page::none("Nothing yet."),
    ]);
    let side = page::tbox(
        "About this task",
        [
            page::tbox_head("Draft the pricing page", "Claude is on it"),
            page::tbox_facts([page::fact("Asked by Ada Lovelace yesterday")]),
        ],
    );
    let head = page::detail_head([chip_kind("Task"), page::doc_state("Claude is on it")]);
    col()
        .key(key.to_owned())
        .size(width, height)
        .fill(t.canvas)
        .child(page::detail(Some(head), [page::page(main, side)]))
}

fn who_rows(t: Theme, key: &str, width: f32) -> El {
    let who = |key: &str, mark, name: &str, what, now: &str, large, off| {
        let row = page::who(key.to_owned(), mark, name, what, now, large, off);
        if off { row } else { row.on_press(none) }
    };
    shown(
        t,
        key,
        width,
        [
            who(
                "p-who-a",
                face(Face::Person, "AL"),
                "Ada Lovelace",
                Some("Design"),
                "2 things wait",
                true,
                false,
            ),
            who(
                "p-who-b",
                face(Face::Claude, "CL"),
                "Claude for Ada",
                Some(WHAT),
                "On the pricing page",
                false,
                false,
            ),
            who(
                "p-who-off",
                face(Face::Other, "GE"),
                "A skill that is not installed",
                None,
                "comes with the plugin",
                false,
                true,
            ),
            page::adds([
                page::who_plain("Release notes", "Writes what changed, in plain words"),
                page::who_plain(
                    "A service with a very long name that goes on to a second line",
                    "Watches the deploys",
                ),
            ]),
        ],
    )
}

fn bar(t: Theme, key: &str, width: f32, kinds: &[Format], active: Option<Format>) -> El {
    shown(
        t,
        key,
        width,
        [compose::format_bar(
            kinds,
            active,
            false,
            |_: &mut Gallery, _, _: &mut Tx| {},
        )],
    )
}

/// A floating bar low over a patch of page.
fn floating(t: Theme, key: &str, width: f32, height: f32) -> El {
    el().key(key.to_owned())
        .size(width, height)
        .fill(t.canvas)
        .child(col().w_full().h_full().child(compose::format_bar(
            &DOC_FORMATS,
            Some(Format::Heading),
            true,
            |_: &mut Gallery, _, _: &mut Tx| {},
        )))
}

/// What a pictured message box shows besides its text.
#[derive(Clone, Copy, Default)]
struct Look<'a> {
    record: Option<(&'static str, bool, bool)>,
    can_send: bool,
    problem: Option<&'a str>,
    bare: bool,
}

fn boxed(t: Theme, key: &str, width: f32, edit: &TextEdit, bind: fn(El) -> El, look: Look) -> El {
    let field_key = format!("{key}-field");
    let field = bind(compose::message_field(
        edit,
        &field_key,
        "Reply",
        "Reply to Ada…",
    ));
    let bar = compose::format_bar(
        &CHAT_FORMATS,
        None,
        false,
        |_: &mut Gallery, _, _: &mut Tx| {},
    );
    let record = look
        .record
        .map(|(label, on, off)| controls::record(format!("{key}-rec"), label, on).off(off));
    let send = controls::btn(Kind::Accent, Size::Composer, format!("{key}-send"), "Send")
        .off(!look.can_send);
    let composer = compose::message_box(
        &field_key,
        MessageBox {
            field,
            bar,
            record,
            send,
            above: Vec::new(),
            problem: look.problem.map(compose::problem).into_iter().collect(),
        },
    );
    let composer = if look.bare {
        compose::bare(composer)
    } else {
        composer
    };
    shown(t, key, width, [composer])
}

pub(super) fn states(fields: &Fields) -> El {
    let t = theme();
    let heads = [
        shown(
            t,
            "p-head",
            700.,
            [page::detail_head([
                chip_kind("Person"),
                page::doc_state(WHAT),
            ])],
        ),
        shown(
            t,
            "p-head-long",
            420.,
            [page::detail_head([
                chip_kind("Task"),
                page::head_title("A title that is far too long for the header of a narrow pane"),
                page::head_meta("and a few words after it that are cut as well"),
            ])],
        ),
        shown(
            t,
            "p-titles",
            640.,
            [
                page::page_title("Pricing page"),
                page::who_title(
                    marks::avatar(Face::Person, "AL", AvatarSize::Title),
                    "Ada Lovelace",
                ),
                page::stand(None, "Working on two things."),
                page::section_head("Waiting for you", "3"),
                page::none("Nothing waits here."),
            ],
        ),
        shown(
            t,
            "p-titles-narrow",
            300.,
            [
                page::page_title("A page title that goes on to more lines than one"),
                page::page_title(WORD),
                page::stand(
                    None,
                    "A long sentence of where it stands, which goes on to a second line.",
                ),
                page::section_head("Instructions, skills and memory", "12 of them"),
            ],
        ),
        shown(
            t,
            "p-crumbs",
            560.,
            [page::crumbs(
                "Where you are",
                [
                    page::crumb("p-crumb-a", "Product").on_press(none),
                    page::crumb("p-crumb-b", "You").on_press(none),
                ],
                "Claude for Ada",
            )],
        ),
        shown(
            t,
            "p-crumbs-narrow",
            260.,
            [page::crumbs(
                "Where you are in this task",
                [
                    page::crumb("p-crumb-c", "The whole task").on_press(none),
                    page::crumb("p-crumb-d", "A part with a long name that wraps onto lines")
                        .on_press(none),
                ],
                "Write the launch note for Monday",
            )],
        ),
    ];
    let pages = [
        framed(t, "p-page", 900., 520.),
        framed(t, "p-page-narrow", 640., 640.),
        shown(
            t,
            "p-doc",
            900.,
            [page::doc_page([
                page::page_title("Pricing page"),
                rune::text("A document's column leaves room at its right for the comments on it.")
                    .font(t.t_body)
                    .color(t.ink)
                    .wrap(),
            ])],
        ),
        shown(t, "p-tbox", 272., [info_box()]),
        who_rows(t, "p-who", 640.),
        who_rows(t, "p-who-narrow", 340.),
    ];
    let bars = [
        bar(t, "p-fmt-chat", 560., &CHAT_FORMATS, None),
        bar(t, "p-fmt-pressed", 560., &CHAT_FORMATS, Some(Format::Bold)),
        bar(t, "p-fmt-doc", 900., &DOC_FORMATS, None),
        bar(t, "p-fmt-narrow", 300., &CHAT_FORMATS, None),
        floating(t, "p-float", 900., 120.),
        floating(t, "p-float-narrow", 360., 200.),
    ];
    let record = Some(("Record", false, false));
    let ready = Look {
        record,
        can_send: true,
        ..Look::default()
    };
    let blank = Look {
        record,
        ..Look::default()
    };
    let boxes = [
        boxed(
            t,
            "p-box",
            700.,
            &fields.empty,
            |f| f.on_edit(|s: &mut Gallery| &mut s.fields.page.empty),
            blank,
        ),
        boxed(
            t,
            "p-box-filled",
            700.,
            &fields.filled,
            |f| f.on_edit(|s: &mut Gallery| &mut s.fields.page.filled),
            ready,
        ),
        boxed(
            t,
            "p-box-tall",
            700.,
            &fields.tall,
            |f| f.on_edit(|s: &mut Gallery| &mut s.fields.page.tall),
            ready,
        ),
        boxed(
            t,
            "p-box-narrow",
            360.,
            &fields.long,
            |f| f.on_edit(|s: &mut Gallery| &mut s.fields.page.long),
            ready,
        ),
        boxed(
            t,
            "p-box-record",
            700.,
            &fields.empty.clone(),
            |f| f,
            Look {
                record: Some(("Stop", true, false)),
                ..Look::default()
            },
        ),
        boxed(
            t,
            "p-box-stopping",
            700.,
            &fields.empty.clone(),
            |f| f,
            Look {
                record: Some(("Stop", true, true)),
                ..Look::default()
            },
        ),
        boxed(
            t,
            "p-box-call",
            700.,
            &fields.empty.clone(),
            |f| f,
            Look {
                record: Some(("Record", false, true)),
                ..Look::default()
            },
        ),
        boxed(
            t,
            "p-box-problem",
            700.,
            &fields.empty.clone(),
            |f| f,
            Look {
                problem: Some("The microphone is off for HyperIdle."),
                ..blank
            },
        ),
        boxed(
            t,
            "p-box-bare",
            640.,
            &fields.empty.clone(),
            |f| f,
            Look {
                record: None,
                bare: true,
                ..Look::default()
            },
        ),
    ];
    col()
        .key("p-all")
        .gap(t.sp_4)
        .items_start()
        .children(heads)
        .children(pages)
        .children(bars)
        .children(boxes)
}
