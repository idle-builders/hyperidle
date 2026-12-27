//! ReviewPart.tsx at rest: each part of a review in its frame, without pointing or pins.

use super::{line, list, strong, words};
use crate::State;
use crate::design::{
    controls::{Css, button},
    doc,
    marks::tight_col,
    theme,
};
use crate::reader::{self, string};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rune::image::{Image, ImageCache};
use rune::{El, GrowthSpec, SurfaceFit, Waker, col, el, row, text};
use rune_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};

static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "macos")]
const PREVIEW_ERROR: &str = "Couldn’t open preview.";

const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
const IMAGE_TIMEOUT: Duration = Duration::from_secs(30);

/// Above this many lines, a code part mounts only the lines in view.
const VIRTUAL_CODE_LINES: usize = 200;

#[derive(Clone, Copy)]
enum DiffOp {
    Same,
    Add,
    Del,
}

enum CodeRow {
    File(String),
    Line {
        number: String,
        op: DiffOp,
        text: String,
    },
}

struct Picture {
    image: Option<Image>,
    /// The read of an image at a web address.
    fetch: Option<Receiver<Vec<u8>>>,
    drawn: bool,
}

/// What the parts need beyond their words.
pub(super) struct Shown {
    pub(super) wake: Waker,
    images: ImageCache,
    pictures: HashMap<(String, String), Picture>,
    texts: Vec<Option<Vec<doc::Block>>>,
    codes: Vec<Option<Vec<CodeRow>>>,
    /// Counts the readings of `parts` and finished image decodes.
    version: u64,
    /// The sealed window of a preview, closed with the page.
    #[cfg(target_os = "macos")]
    preview: Option<hyperidle_viewer::Window>,
}

impl Shown {
    pub(super) fn new(wake: Waker) -> Self {
        Self {
            images: ImageCache::new(wake.clone()),
            wake,
            pictures: HashMap::new(),
            texts: Vec::new(),
            codes: Vec::new(),
            version: NEXT_VERSION.fetch_add(1, Ordering::Relaxed),
            #[cfg(target_os = "macos")]
            preview: None,
        }
    }

    pub(super) fn read(&mut self, parts: &[Value]) {
        self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
        self.texts.clear();
        self.texts.reserve(parts.len());
        self.codes.clear();
        self.codes.reserve(parts.len());
        for part in parts {
            let id = string(part, "id").unwrap_or_default();
            match string(part, "kind") {
                Some("text") => {
                    // A single line break in an agent's words stays a line break.
                    let body = string(part, "body").unwrap_or_default();
                    let blocks = doc::parse(&soft_breaks(body));
                    self.texts.push(Some(blocks));
                    self.codes.push(None);
                }
                Some("code") => {
                    self.texts.push(None);
                    self.codes.push(Some(read_code(part)));
                }
                Some("image") => {
                    self.texts.push(None);
                    self.codes.push(None);
                    let url = string(part, "url").unwrap_or_default();
                    let key = (id.to_owned(), url.to_owned());
                    if !self.pictures.contains_key(&key) {
                        let picture = self.picture(url);
                        self.pictures.insert(key, picture);
                    }
                }
                _ => {
                    self.texts.push(None);
                    self.codes.push(None);
                }
            }
        }
    }

    fn code_row(&self, part: usize, row: usize) -> Option<&CodeRow> {
        self.codes.get(part)?.as_deref()?.get(row)
    }

    fn picture(&self, url: &str) -> Picture {
        let mut picture = Picture {
            image: data_bytes(url).map(|bytes| self.images.load(bytes)),
            fetch: None,
            drawn: false,
        };
        if is_http_url(url) {
            let (send, receive) = mpsc::channel();
            picture.fetch = Some(receive);
            let (url, wake) = (url.to_owned(), self.wake.clone());
            thread::spawn(move || {
                // No X-API-Key or cookies: sign-in never leaves for image hosts.
                let request = rune_http::Request::get(url).timeout(IMAGE_TIMEOUT);
                let bytes = crate::transport::client()
                    .send(&request)
                    .ok()
                    .filter(|r| r.status() == 200)
                    .and_then(|r| r.read_to_end_limited(MAX_IMAGE_BYTES).ok());
                if send.send(bytes.unwrap_or_default()).is_ok() {
                    wake();
                }
            });
        }
        picture
    }

    /// Whether a picture has arrived since the last time.
    pub(super) fn poll(&mut self) -> bool {
        let mut changed = false;
        for picture in self.pictures.values_mut() {
            if let Some(fetch) = &picture.fetch {
                match fetch.try_recv() {
                    Ok(bytes) => {
                        picture.image = (!bytes.is_empty()).then(|| self.images.load(bytes));
                        if picture.image.is_none() {
                            picture.drawn = true;
                            changed = true;
                        }
                    }
                    Err(TryRecvError::Empty) => continue,
                    Err(TryRecvError::Disconnected) => {
                        picture.drawn = true;
                        changed = true;
                    }
                }
                picture.fetch = None;
            }
            if !picture.drawn
                && picture
                    .image
                    .as_ref()
                    .is_some_and(|i| i.is_ready() || i.error().is_some())
            {
                picture.drawn = true;
                changed = true;
            }
        }
        if changed {
            self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
        }
        changed
    }

    /// app.css `.art`, one for each part.
    pub(super) fn view(&self, round: &str, parts: &[Value]) -> Vec<El> {
        let t = theme();
        let look = t.accent.r.to_bits();
        let mut seen = HashSet::with_capacity(parts.len());
        parts
            .iter()
            .enumerate()
            .map(|(index, part)| {
                let raw_id = string(part, "id").unwrap_or_default();
                let slot = if !raw_id.is_empty() && seen.insert(raw_id) {
                    raw_id.to_owned()
                } else {
                    format!("{raw_id}#{index}")
                };
                let key = format!("art-{slot}");
                let virtual_code = self
                    .codes
                    .get(index)
                    .and_then(Option::as_deref)
                    .is_some_and(|rows| rows.len() > VIRTUAL_CODE_LINES);
                if virtual_code {
                    self.frame(&key, &slot, index, part, look)
                } else {
                    rune::memo(
                        key.clone(),
                        (round, self.version, look, slot.as_str()),
                        || self.frame(&key, &slot, index, part, look),
                    )
                }
            })
            .collect()
    }

    fn frame(&self, key: &str, slot: &str, index: usize, part: &Value, look: u32) -> El {
        let t = theme();
        let of = |field| string(part, field).unwrap_or_default();
        let bar = row()
            .key(format!("art-bar-{slot}"))
            .w_full()
            .items_center()
            .gap(t.sp_2)
            .px(t.sp_4)
            .py(t.sp_3)
            .border_sides([0., 0., t.line_w, 0.], t.line)
            .border_layout()
            .fill(t.canvas)
            .clip_corners([t.r, t.r, 0., 0.])
            .child(text(of("label").to_owned()).font(t.t_label).color(t.ink_3))
            .child(line(&title(part), t.t_meta, t.ink_3));
        let kind = of("kind");
        let body = col()
            .key(format!("art-body-{slot}"))
            .w_full()
            .clip_corners([0., 0., t.r, t.r]);
        let body = match kind {
            "code" => body.children(self.code(slot, index, look)),
            "preview" => body.children(self.preview(slot, part)),
            _ => body.padding(t.sp_6).children(match kind {
                "text" => self.mail(slot, index, part),
                "numbers" => Some(numbers(slot, part)),
                "items" => Some(items(slot, part)),
                "image" => self.image(slot, part),
                _ => None,
            }),
        };
        col()
            .key(key.to_owned())
            .w_full()
            .radius(t.r)
            .border(t.line_w, t.line)
            .border_layout()
            .fill(t.surface)
            .box_shadow(t.sh_1[0])
            .child(bar)
            .child(body)
    }

    /// An agent's words as a document reads, under who they are for.
    fn mail(&self, slot: &str, index: usize, part: &Value) -> Option<El> {
        let t = theme();
        let meta: Vec<El> = [("To", "to"), ("Subject", "subject")]
            .into_iter()
            .filter_map(|(label, field)| {
                let value = string(part, field).filter(|v| !v.is_empty())?;
                let mut bold = t.t_meta;
                bold.weight = 600.; // app.css .mail-meta b
                Some(
                    row()
                        .items_start()
                        .gap(t.sp_3) // app.css .mail-meta b, and the space after it
                        .child(text(label).font(bold).color(t.ink_2))
                        .child(words(value, t.t_meta, t.ink_3).min_w(0.)),
                )
            })
            .collect();
        let meta = (!meta.is_empty()).then(|| {
            tight_col()
                .w_full()
                .pb(t.sp_3)
                .border_sides([0., 0., t.line_w, 0.], t.line)
                .border_layout()
                .children(meta)
        });
        let blocks = self.texts.get(index)?.as_deref()?;
        let key = format!("review-text-{slot}");
        Some(
            col()
                .w_full()
                .max_w(560.) // app.css .mail
                .gap(t.sp_3)
                .children(meta)
                .child(doc::body::<State>(
                    &key,
                    self.version,
                    blocks,
                    reader::follow,
                )),
        )
    }

    /// app.css `.shot`: at its own size, smaller when there is less room, in the middle.
    fn image(&self, slot: &str, part: &Value) -> Option<El> {
        let t = theme();
        let id = string(part, "id").unwrap_or_default();
        let url = string(part, "url").unwrap_or_default();
        let alt = string(part, "alt")
            .or_else(|| string(part, "title"))
            .unwrap_or_default();
        let image = self
            .pictures
            .get(&(id.to_owned(), url.to_owned()))?
            .image
            .as_ref();
        let size = image.and_then(Image::intrinsic_size);
        Some(match (image, size) {
            (Some(image), Some([width, height])) if width > 0. && height > 0. => col()
                .key(format!("review-image-{slot}"))
                .w_full()
                .items_center()
                .child(
                    el().role("img")
                        .label(alt.to_owned())
                        .w_full()
                        .max_w(width)
                        .aspect_ratio(width / height)
                        .pixels_fit(image.pixels(), SurfaceFit::Fit),
                ),
            _ => words(alt, t.t_body, t.ink),
        })
    }

    /// A page is only seen in a sealed window of its own, until it shows here.
    fn preview(&self, slot: &str, part: &Value) -> Option<El> {
        let t = theme();
        #[cfg(target_os = "macos")]
        {
            let url = string(part, "url")?;
            if !url.get(..5)?.eq_ignore_ascii_case("data:") {
                return None;
            }
            let part_id = string(part, "id").unwrap_or_default().to_owned();
            Some(
                row().w_full().justify_end().px(t.sp_4).py(t.sp_2).child(
                    button(format!("review-preview-{slot}"), "Open preview")
                        .on_press(move |s: &mut State| s.open_preview(&part_id)),
                ),
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (slot, part, t);
            None
        }
    }

    /// app.css `.code-line`, file by file. Large diffs mount only the lines in view.
    fn code(&self, slot: &str, index: usize, look: u32) -> Vec<El> {
        let Some(rows) = self.codes.get(index).and_then(Option::as_deref) else {
            return Vec::new();
        };
        if rows.len() <= VIRTUAL_CODE_LINES {
            return rows
                .iter()
                .enumerate()
                .map(|(n, r)| code_row_view(slot, n, r))
                .collect();
        }
        let t = theme();
        let prefix_key = format!("code-{slot}");
        let prefix_build = slot.to_owned();
        vec![
            col()
                .key(format!("code-rows-{slot}"))
                .w_full()
                .growth(GrowthSpec::default())
                .scroll_anchor_off_top()
                .instant_changes()
                .virtual_rows(
                    rows.len(),
                    t.t_data.line_height,
                    move |_: &State, n| format!("{prefix_key}-{n}").into(),
                    move |s: &State, n| {
                        let row = s
                            .navigation
                            .review
                            .as_ref()
                            .and_then(|open| open.shown.code_row(index, n));
                        match row {
                            Some(row) => code_row_view(&prefix_build, n, row),
                            None => el(),
                        }
                    },
                )
                .virtual_rows_version((self.version, look)),
        ]
    }
}

impl State {
    #[cfg(target_os = "macos")]
    fn open_preview(&mut self, part: &str) {
        let Some(open) = &mut self.navigation.review else {
            return;
        };
        let html = open
            .round()
            .and_then(|round| {
                list(super::payload(round), "parts")
                    .iter()
                    .find(|p| string(p, "id") == Some(part))
            })
            .and_then(|p| crate::inline_page::page("preview", string(p, "url")?));
        open.shown.preview = None;
        open.shown.preview = html.and_then(|html| hyperidle_viewer::Window::open(&html));
        open.problem = open
            .shown
            .preview
            .is_none()
            .then(|| PREVIEW_ERROR.to_owned());
    }
}

/// Turns a single newline outside fenced code blocks into a Markdown hard break (`  \n`),
/// matching markdown-it's `breaks: true` used by ReviewPart.tsx `Text`.
pub(super) fn soft_breaks(body: &str) -> String {
    let mut out = String::with_capacity(body.len() + 32);
    let mut fence: Option<(char, usize)> = None;
    let lines: Vec<&str> = body
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start_matches(' ');
        if line.len() - trimmed.len() <= 3
            && let Some(ch @ ('`' | '~')) = trimmed.chars().next()
        {
            let run = trimmed.chars().take_while(|&c| c == ch).count();
            if run >= 3 {
                match fence {
                    None if ch == '~' || !trimmed[run..].contains('`') => {
                        fence = Some((ch, run));
                    }
                    Some((fch, frun))
                        if fch == ch && run >= frun && trimmed[run..].trim().is_empty() =>
                    {
                        fence = None;
                    }
                    _ => {}
                }
            }
        }
        out.push_str(line);
        if i + 1 < lines.len() {
            if fence.is_none() && !line.is_empty() && !lines[i + 1].is_empty() {
                out.push_str("  ");
            }
            out.push('\n');
        }
    }
    out
}

/// The words in the part's bar, after its kind: its title, and for code how much changed.
fn title(part: &Value) -> String {
    let title = string(part, "title").unwrap_or_default();
    if string(part, "kind") != Some("code") {
        return title.to_owned();
    }
    let count = |op| {
        list(part, "files")
            .iter()
            .flat_map(|f| list(f, "hunks"))
            .flat_map(|h| list(h, "lines"))
            .filter(|l| string(l, "op") == Some(op))
            .count()
    };
    format!("{title} · +{} −{}", count("add"), count("del"))
}

fn is_http_url(url: &str) -> bool {
    url.get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case("http://"))
        || url
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
}

fn data_bytes(url: &str) -> Option<Vec<u8>> {
    if !url.get(..5)?.eq_ignore_ascii_case("data:") {
        return None;
    }
    let (about, payload) = url[5..].split_once(',')?;
    let base64 = about.len() >= 7 && about[about.len() - 7..].eq_ignore_ascii_case(";base64");
    if base64 {
        if payload.bytes().any(|b| b.is_ascii_whitespace()) {
            let cleaned: Vec<u8> = payload
                .bytes()
                .filter(|b| !b.is_ascii_whitespace())
                .collect();
            STANDARD.decode(cleaned).ok()
        } else {
            STANDARD.decode(payload).ok()
        }
    } else {
        Some(percent_encoding::percent_decode_str(payload).collect())
    }
}

fn line_number(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn read_code(part: &Value) -> Vec<CodeRow> {
    let files = list(part, "files");
    let mut rows = Vec::new();
    for file in files {
        if files.len() > 1 {
            rows.push(CodeRow::File(
                string(file, "path").unwrap_or_default().to_owned(),
            ));
        }
        for hunk in list(file, "hunks") {
            for changed in list(hunk, "lines") {
                let op = match string(changed, "op") {
                    Some("add") => DiffOp::Add,
                    Some("del") => DiffOp::Del,
                    _ => DiffOp::Same,
                };
                rows.push(CodeRow::Line {
                    number: line_number(changed.get("n")),
                    op,
                    text: string(changed, "text").unwrap_or_default().to_owned(),
                });
            }
        }
    }
    rows
}

fn code_row_view(slot: &str, index: usize, entry: &CodeRow) -> El {
    let t = theme();
    match entry {
        CodeRow::File(path) => row()
            .key(format!("code-{slot}-{index}"))
            .w_full()
            .px(t.sp_4)
            .py(t.sp_2)
            .border_sides([0., 0., t.line_w, 0.], t.line)
            .border_layout()
            .child(words(path.as_str(), t.t_meta, t.ink_3)),
        CodeRow::Line { number, op, text } => {
            let (sign, fill) = match op {
                DiffOp::Add => ("+", Some(t.diff_in)),
                DiffOp::Del => ("-", Some(t.diff_out)),
                DiffOp::Same => (" ", None),
            };
            let code =
                |words: &str, color| rune::text(words.to_owned()).font(t.t_data).color(color);
            let key = format!("code-{slot}-{index}");
            let base = row()
                .key(key.clone())
                .w_full()
                .items_start()
                .hover_fill(t.sunk)
                .child(
                    row()
                        .w(48.) // app.css .code-line
                        .justify_end()
                        .pr(t.sp_2)
                        .child(code(number, t.ink_3)),
                )
                .child(row().w(16.).child(code(sign, t.ink)))
                .child(
                    row()
                        .key(format!("{key}-text"))
                        .grow(1.)
                        .min_w(0.)
                        .scroll_x()
                        .child(code(text, t.ink).nowrap().select_text()),
                );
            match fill {
                Some(fill) => base.fill(fill),
                None => base,
            }
        }
    }
}

/// app.css `.kpis`.
fn numbers(slot: &str, part: &Value) -> El {
    let t = theme();
    let mut value = t.t_metric;
    value.size = 24.; // app.css .kpi b
    value.line_height = 24.;
    let mut delta = t.t_meta;
    delta.weight = 600.; // app.css .kpi-delta
    let figures = list(part, "figures")
        .iter()
        .enumerate()
        .map(|(index, figure)| {
            let of = |field| string(figure, field).unwrap_or_default();
            let color = match figure.get("good").and_then(Value::as_bool) {
                Some(true) => t.live,
                Some(false) => t.wait,
                None => t.ink,
            };
            let change = string(figure, "change").filter(|c| !c.is_empty()).map(|c| {
                // The line is as tall as the text around it.
                row()
                    .min_h(t.t_body.line_height)
                    .items_center()
                    .child(words(c, delta, color))
            });
            col()
                .key(format!("figure-{slot}-{index}"))
                .min_w(0.)
                .justify_center()
                .padding(t.sp_3)
                .radius(t.r_sm)
                .border(t.line_w, t.line)
                .border_layout()
                .fill(t.canvas)
                .hover_border(t.line_strong)
                .child(words(of("label"), t.t_label, t.ink_3))
                .child(words(of("value"), value, t.ink))
                .children(change)
        });
    el().w_full()
        .auto_fit_columns(150.) // app.css .kpis
        .gap(t.sp_3)
        .children(figures)
}

/// app.css `.items`.
fn items(slot: &str, part: &Value) -> El {
    let t = theme();
    let items = list(part, "items").iter().enumerate().map(|(index, item)| {
        let of = |field| string(item, field).unwrap_or_default();
        col()
            .key(format!("item-{slot}-{index}"))
            .w_full()
            .gap(t.sp_1)
            .px(t.sp_4)
            .py(t.sp_3)
            .radius(t.r_sm)
            .border(t.line_w, t.line)
            .border_layout()
            .fill(t.canvas)
            .hover_border(t.line_strong)
            .child(words(of("title"), strong(), t.ink))
            .child(words(of("body"), t.t_body, t.ink_2))
    });
    col().w_full().gap(t.sp_3).children(items)
}
