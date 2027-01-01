//! ReviewPart.tsx: each part of a review in its frame.

use super::pins::{self, Layer};
use super::{list, spots, strong, words};
use crate::State;
use crate::design::{
    controls::{Css, pressable, tool_button},
    doc,
    marks::{self, tight_col},
    theme,
};
use crate::reader::{self, string};
use hyperidle_domain::base64;
use rune::image::{AnimationControl, Image, ImageCache, Pixels, SvgRasterOptions};
use rune::{
    Cursor, Drag, El, GrowthSpec, PointerEvent, SelectionChange, SurfaceFit, TextSelection, Tx,
    Waker, col, el, row, text,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    rc::Rc,
    sync::{
        Arc, Once,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};

static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "macos")]
pub(super) const PREVIEW_ERROR: &str = "Couldn’t open preview.";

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

/// A code part as read: its lines, and how many of them came and went.
struct Code {
    rows: Vec<CodeRow>,
    added: usize,
    removed: usize,
}

enum CodeRow {
    File(Arc<str>),
    Line {
        /// The file it is a line of, one copy for all its lines.
        file: Arc<str>,
        /// Its number as the review gives it (if present), and as it reads in the gutter.
        at: Option<Value>,
        number: String,
        op: DiffOp,
        text: String,
    },
}

/// Where a line of code stands in its part.
pub(super) struct Line {
    pub(super) row: usize,
    pub(super) top: f32,
    pub(super) height: f32,
}

/// app.css `.code-line` and `.code-file`: the heights of a line and of a file's name over its
/// lines.
fn row_heights() -> (f32, f32) {
    let t = theme();
    let file = t.t_meta.line_height + 2. * t.sp_2 + t.line_w;
    (t.t_data.line_height, file)
}

struct Picture {
    image: Option<Image>,
    play_once: Option<Pixels>,
    /// The read of an image at a web address.
    fetch: Option<Receiver<Vec<u8>>>,
    drawn: bool,
}

impl Picture {
    fn load(&mut self, cache: &ImageCache, bytes: Vec<u8>) {
        // Rune recognises XML (with optional BOM) and compressed SVG before decoding.
        let xml = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        if xml.trim_ascii_start().starts_with(b"<") || bytes.starts_with(&[0x1f, 0x8b]) {
            svg_fonts();
        }
        // Rune 307a983 loops a GIF with no repeat extension forever. Keep its normal
        // playback for explicit counts, including zero (repeat forever).
        let once = bytes.starts_with(b"GIF")
            && rune_codecs::gif::read_info(&bytes, Default::default())
                .is_ok_and(|info| info.repeat == rune_codecs::gif::Repeat::Finite(0));
        let image = cache.load(bytes);
        if once {
            let control = AnimationControl::new();
            control.set_looping(false);
            let pixels = image.pixels().with_animation_control(&control);
            self.play_once = Some(pixels);
        }
        self.image = Some(image);
    }
}

/// Rune seeds SVG text with the app's fonts. Use the Mac's browser faces for reviews instead.
/// One face stands for every unnamed family: charts mostly ask for sans-serif.
fn svg_fonts() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut options = SvgRasterOptions::new(0).fallback_family("Helvetica");
        for name in ["Helvetica", "Times", "Courier", "Menlo"] {
            // A Mac without one keeps the others.
            if let Ok(bytes) = std::fs::read(format!("/System/Library/Fonts/{name}.ttc")) {
                options = options.font_bytes(bytes);
            }
        }
        if let Err(why) = ImageCache::set_default_svg_fonts(&options) {
            eprintln!("SVG pictures are drawn without words: {why}");
        }
    });
}

/// What the parts need beyond their words.
pub(super) struct Shown {
    pub(super) wake: Waker,
    images: ImageCache,
    pictures: HashMap<(String, String), Picture>,
    texts: Vec<Option<Rc<[Rc<doc::Block>]>>>,
    /// Where each word of a text stands in its source.
    words: Vec<Vec<spots::Word>>,
    codes: Vec<Option<Code>>,
    /// Counts the readings of `parts` and finished image decodes.
    version: u64,
    /// The pages running in preview parts, by slot.
    #[cfg(target_os = "macos")]
    pub(super) pages: HashMap<String, super::live::Running>,
}

impl Shown {
    pub(super) fn new(wake: Waker) -> Self {
        Self {
            images: ImageCache::new(wake.clone()),
            wake,
            pictures: HashMap::new(),
            texts: Vec::new(),
            words: Vec::new(),
            codes: Vec::new(),
            version: NEXT_VERSION.fetch_add(1, Ordering::Relaxed),
            #[cfg(target_os = "macos")]
            pages: HashMap::new(),
        }
    }

    pub(super) fn read(&mut self, parts: &[Value]) {
        self.version = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
        self.texts.clear();
        self.texts.reserve(parts.len());
        self.codes.clear();
        self.codes.reserve(parts.len());
        self.words.clear();
        let mut previous = std::mem::take(&mut self.pictures);
        for part in parts {
            let id = string(part, "id").unwrap_or_default();
            match string(part, "kind") {
                Some("text") => {
                    // A single line break in an agent's words stays a line break.
                    let body = string(part, "body").unwrap_or_default();
                    let blocks = doc::parse(&soft_breaks(body));
                    self.words.resize_with(self.texts.len(), Vec::new);
                    self.words.push(spots::words(&blocks, body));
                    self.texts.push(Some(blocks.into()));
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
                        let picture = previous.remove(&key).unwrap_or_else(|| self.picture(url));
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

    fn rows(&self, part: usize) -> Option<&[CodeRow]> {
        Some(&self.codes.get(part)?.as_ref()?.rows)
    }

    fn code_row(&self, part: usize, row: usize) -> Option<&CodeRow> {
        self.rows(part)?.get(row)
    }

    /// The words in the bar of part `index`, after its kind: its title, and for code how much
    /// changed.
    pub(super) fn title(&self, index: usize, part: &Value) -> String {
        let title = string(part, "title").unwrap_or_default();
        match self.codes.get(index).and_then(Option::as_ref) {
            Some(code) => format!("{title} · +{} −{}", code.added, code.removed),
            None => title.to_owned(),
        }
    }

    /// The first line of part `index` that is line `line` of `file`, the removed one or not.
    pub(super) fn line(
        &self,
        index: usize,
        file: &str,
        line: Option<&Value>,
        removed: bool,
    ) -> Option<Line> {
        let (height, named) = row_heights();
        let mut top = 0.;
        // What it reads settles nearly every row; a missing number and a null one read the same.
        let (reads, wanted) = (line_number(line), js_line(line));
        for (row, entry) in self.rows(index)?.iter().enumerate() {
            match entry {
                CodeRow::Line {
                    file: of,
                    at,
                    number,
                    op,
                    ..
                } => {
                    if *number == reads
                        && matches!(op, DiffOp::Del) == removed
                        && **of == *file
                        && js_line(at.as_ref()) == wanted
                    {
                        return Some(Line { row, top, height });
                    }
                    top += height;
                }
                CodeRow::File(_) => top += named,
            }
        }
        None
    }

    /// The spot for the words selected in part `index`, a text.
    pub(super) fn selection_spot(&self, index: usize, selection: &TextSelection) -> Option<Value> {
        let blocks = self.texts.get(index)?.as_deref()?;
        // Each selected text is a block, and its key ends in `t` and the block's number.
        let places: Vec<(spots::Place, spots::Place)> = selection
            .texts()
            .iter()
            .filter(|s| s.is_selected())
            .filter_map(|s| {
                let block: usize = s.key()?.rsplit_once("-t")?.1.parse().ok()?;
                let shown = blocks.get(block)?;
                let at = |byte| (block, doc::block_offset(shown, byte));
                Some((at(s.range().start), at(s.range().end)))
            })
            .collect();
        let from = places.iter().map(|p| p.0).min()?;
        let to = places.iter().map(|p| p.1).max()?;
        let words = self.words.get(index)?;
        let found = spots::stretch(blocks, words, from, to)?;
        Some(spots::range(found.start, found.end))
    }

    /// The last letter of one range spot in text part `index`, to be found by the layout.
    fn range_mark(
        &self,
        index: usize,
        slot: &str,
        pin: &str,
        spot: &Value,
    ) -> Option<(usize, Range<usize>, String)> {
        if string(spot, "kind") != Some("range") {
            return None;
        }
        let blocks = self.texts.get(index)?.as_deref()?;
        let words = self.words.get(index)?;
        let place = |field| spot.get(field).and_then(Value::as_u64).map(|v| v as usize);
        let (block, bytes) = spots::last_letter(blocks, words, place("start")?, place("end")?)?;
        let drawn = |byte| doc::shown_offset(&blocks[block], byte);
        Some((
            block,
            drawn(bytes.start)..drawn(bytes.end),
            pins::range_key(slot, pin),
        ))
    }

    /// The last letters of the ranges pointed at in text part `index`.
    fn marks(&self, index: usize, slot: &str, id: &str, layer: &Layer) -> doc::Marks {
        let pins = layer.pins.iter().filter(|p| p.part == id);
        let at = pins
            .filter_map(|p| Some((p.id, p.from.get("spot")?)))
            .chain(layer.open.point.draft_spot(id).map(|spot| ("draft", spot)))
            .filter_map(|(pin, spot)| self.range_mark(index, slot, pin, spot))
            .collect();
        doc::Marks {
            prefix: format!("review-text-{slot}-"),
            at,
        }
    }

    fn picture(&self, url: &str) -> Picture {
        let mut picture = Picture {
            image: None,
            play_once: None,
            fetch: None,
            drawn: false,
        };
        if let Some(bytes) = data_bytes(url) {
            picture.load(&self.images, bytes);
        } else if is_http_url(url) && crate::transport::address(url).is_some() {
            let (send, receive) = mpsc::channel();
            picture.fetch = Some(receive);
            let (url, wake) = (url.to_owned(), self.wake.clone());
            thread::spawn(move || {
                // No X-API-Key or cookies: sign-in never leaves for image hosts.
                let request = crate::transport::Request::get(url).timeout(IMAGE_TIMEOUT);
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
                        if !bytes.is_empty() {
                            picture.load(&self.images, bytes);
                        } else {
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
    pub(super) fn view(&self, round: &str, parts: &[Value], layer: &Layer) -> Vec<El> {
        slots(parts)
            .enumerate()
            .map(|(index, (slot, part))| {
                let frame = self.frame(round, index, &slot, part, layer);
                if layer.open.point.open.is_none() {
                    return frame;
                }
                // The comments of an open pin hang over whatever comes after their part.
                frame.paint_order(i16::try_from(parts.len() - index).unwrap_or(i16::MAX))
            })
            .collect()
    }

    fn frame(&self, round: &str, index: usize, slot: &str, part: &Value, layer: &Layer) -> El {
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
            .child({
                let title = self.title(index, part);
                marks::flex_words(text(title.clone()).font(t.t_meta), &title, t.t_meta)
                    .color(t.ink_3)
                    .select_text()
            });
        let bar = if matches!(of("kind"), "preview" | "code" | "image") {
            let of = slot.to_owned();
            bar.child(row().grow(1.)).child(
                tool_button(format!("review-wide-{slot}"), "More space")
                    // As the old flex item: its label wraps before the row overflows.
                    .shrink()
                    .min_w(marks::longest_word("space", t.t_label) + 2. * (t.sp_3 + t.line_w))
                    .on_press(move |s: &mut State| s.more_space(of.clone())),
            )
        } else {
            bar
        };
        col()
            .key(format!("art-{slot}"))
            .w_full()
            .radius(t.r)
            .border(t.line_w, t.line)
            .border_layout()
            .fill(t.surface)
            .box_shadow(t.sh_1[0])
            .child(bar)
            .child(self.body(round, index, slot, part, layer, false))
    }

    /// ReviewPart.tsx `PartBody`: what the part shows, its pins and the open one's thread.
    pub(super) fn body(
        &self,
        round: &str,
        index: usize,
        slot: &str,
        part: &Value,
        layer: &Layer,
        wide: bool,
    ) -> El {
        let t = theme();
        let look = t.accent.r.to_bits();
        let of = |field| string(part, field).unwrap_or_default();
        let kind = of("kind");
        let marks = (kind == "text").then(|| self.marks(index, slot, of("id"), layer));
        let carried = layer.view(index, slot, part);
        let content = |keyed: bool| {
            let content = col().w_full().clip_corners([0., 0., t.r, t.r]);
            let content = if keyed {
                content.key(format!("art-content-{slot}"))
            } else {
                content
            };
            match kind {
                "code" => content.children(self.code(slot, index, look)),
                "preview" => content.children(self.preview(slot, wide)),
                _ => content.padding(t.sp_6).children(match kind {
                    "text" => marks.as_ref().and_then(|m| self.mail(slot, index, part, m)),
                    "numbers" => Some(numbers(slot, part)),
                    "items" => Some(items(slot, part)),
                    "image" => self.image(slot, part),
                    _ => None,
                }),
            }
        };
        let virtual_code = self
            .rows(index)
            .is_some_and(|rows| rows.len() > VIRTUAL_CODE_LINES);
        // A page changes with every word from its web view.
        let content = if virtual_code || kind == "preview" {
            content(true)
        } else {
            let version = (
                round,
                self.version,
                look,
                slot,
                marks.as_ref().map(|m| m.at.clone()),
            );
            rune::memo(format!("art-content-{slot}"), version, || content(false))
        };
        col()
            .key(pins::body_key(slot))
            .w_full()
            .child(content)
            .children(carried)
    }

    /// An agent's words as a document reads, under who they are for.
    fn mail(&self, slot: &str, index: usize, part: &Value, marks: &doc::Marks) -> Option<El> {
        let t = theme();
        let meta: Vec<El> = [("To", "to"), ("Subject", "subject")]
            .into_iter()
            .filter_map(|(label, field)| {
                let value = string(part, field).filter(|v| !v.is_empty())?;
                let bold = crate::design::Theme::semibold(t.t_meta); // app.css .mail-meta b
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
        let blocks = self.texts.get(index)?.as_ref()?;
        let key = format!("review-text-{slot}");
        let mut version = DefaultHasher::new();
        (self.version, &marks.at).hash(&mut version);
        let body =
            doc::marked::<State>(&key, version.finish(), blocks, reader::follow, Some(marks));
        let body = doc::copies(body, blocks);
        let mail = pins::mail_key(slot);
        Some(
            col()
                .key(mail.clone())
                .w_full()
                .max_w(560.) // app.css .mail
                .gap(t.sp_3)
                .cursor(Cursor::Text) // app.css .mail
                .children(meta)
                .child(
                    col()
                        .key(format!("review-words-{slot}"))
                        .w_full()
                        .selection_group(true)
                        .on_pointer_move_local(|s: &mut State, e, tx| {
                            if e.pressing {
                                s.selecting_words(tx.text_selection().is_some());
                            }
                        })
                        .on_selection_change(
                            move |s: &mut State, change: &SelectionChange, tx: &mut Tx| {
                                s.selected(index, &mail, change, tx)
                            },
                        )
                        .child(body),
                ),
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
        let picture = self.pictures.get(&(id.to_owned(), url.to_owned()))?;
        // Only once `poll` has told: the version says nothing of it before.
        let image = picture.image.as_ref().filter(|_| picture.drawn);
        let size = image.and_then(Image::intrinsic_size);
        let shot = col()
            .key(format!("review-shot-{slot}"))
            .role("button")
            .label("Point at a region of the image")
            .focusable(true)
            .w_full()
            .items_center()
            .cursor(Cursor::Crosshair);
        let shot = match (image, size) {
            (Some(image), Some([width, height])) if width > 0. && height > 0. => shot.child(
                el().key(format!("review-image-{slot}"))
                    .role("img")
                    .label(alt.to_owned())
                    .w_full()
                    .max_w(width)
                    .aspect_ratio(width / height)
                    .pixels_fit(
                        picture.play_once.as_ref().unwrap_or(image.pixels()),
                        SurfaceFit::Fit,
                    ),
            ),
            _ => shot.child(
                text(alt.to_owned())
                    .key(format!("review-shot-{slot}-alt"))
                    .font(t.t_body)
                    .color(t.ink)
                    .wrap(),
            ),
        };
        let (pressed, over) = (id.to_owned(), id.to_owned());
        Some(
            shot.on_drag(move |s: &mut State, drag: &mut Drag, _| s.image_drag(&pressed, drag))
                .on_pointer_move_local(move |s: &mut State, at: PointerEvent, _| {
                    s.image_over(&over, at.x, at.y, at.w, at.h)
                }),
        )
    }

    #[cfg(target_os = "macos")]
    fn preview(&self, slot: &str, wide: bool) -> Vec<El> {
        self.page(slot, wide)
    }

    #[cfg(not(target_os = "macos"))]
    fn preview(&self, _: &str, _: bool) -> Vec<El> {
        Vec::new()
    }

    /// app.css `.code-line`, file by file. Large diffs mount only the lines in view.
    fn code(&self, slot: &str, index: usize, look: u32) -> Vec<El> {
        let Some(rows) = self.rows(index) else {
            return Vec::new();
        };
        if rows.len() <= VIRTUAL_CODE_LINES {
            return rows
                .iter()
                .enumerate()
                .map(|(n, r)| code_row_view(slot, index, n, r))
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
                            Some(row) => code_row_view(&prefix_build, index, n, row),
                            None => el(),
                        }
                    },
                )
                .virtual_rows_version((self.version, look))
                .virtual_row_heights(move |s: &State, n| {
                    let (line, file) = row_heights();
                    let row = s
                        .navigation
                        .review
                        .as_ref()
                        .and_then(|open| open.shown.code_row(index, n));
                    match row {
                        Some(CodeRow::File(_)) => file,
                        _ => line,
                    }
                })
                .virtual_row_heights_version(self.version),
        ]
    }
}

impl State {
    /// ReviewPart.tsx `Code`: a pressed line.
    fn point_line(&mut self, index: usize, row: usize) {
        let Some(open) = &self.navigation.review else {
            return;
        };
        let part = open
            .round()
            .and_then(|round| list(super::payload(round), "parts").get(index));
        let Some((id, CodeRow::Line { file, at, op, .. })) = part
            .and_then(|p| string(p, "id"))
            .zip(open.shown.code_row(index, row))
        else {
            return;
        };
        let removed = matches!(op, DiffOp::Del);
        let name = file.rsplit('/').next().unwrap_or(file);
        let gone = if removed { " (removed)" } else { "" };
        let label = format!("{name}:{}{gone}", js_line(at.as_ref()));
        let (id, spot) = (id.to_owned(), spots::line(file, at.as_ref(), removed));
        self.point_at(&id, Some(spot), label);
    }
}

/// Each part and the name it is known by on the page: its id, told apart when two share one.
pub(super) fn slots(parts: &[Value]) -> impl Iterator<Item = (String, &Value)> {
    let mut seen = HashSet::with_capacity(parts.len());
    parts.iter().enumerate().map(move |(index, part)| {
        let id = string(part, "id").unwrap_or_default();
        let slot = if !id.is_empty() && seen.insert(id) {
            id.to_owned()
        } else {
            format!("{id}#{index}")
        };
        (slot, part)
    })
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
            if fence.is_none()
                && !line.is_empty()
                && !lines[i + 1].is_empty()
                // An unpaired backslash already makes a hard break.
                && line.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 0
            {
                out.push_str("  ");
            }
            out.push('\n');
        }
    }
    out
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
            base64::decode(cleaned)
        } else {
            base64::decode(payload)
        }
    } else {
        Some(crate::percent::decode(payload))
    }
}

/// How JS template string `${l.n}` formats a line's `n` field (for `label` and `data-line`).
fn js_line(value: Option<&Value>) -> String {
    match value {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// How React renders `<span class="code-n">{l.n}</span>`: empty for `undefined` and `null`.
fn line_number(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn button_name(parts: &[&str]) -> String {
    parts
        .iter()
        .flat_map(|words| words.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
}

fn read_code(part: &Value) -> Code {
    let files = list(part, "files");
    let mut rows = Vec::new();
    let (mut added, mut removed) = (0, 0);
    for file in files {
        let path: Arc<str> = string(file, "path").unwrap_or_default().into();
        if files.len() > 1 {
            rows.push(CodeRow::File(path.clone()));
        }
        for hunk in list(file, "hunks") {
            for changed in list(hunk, "lines") {
                let op = match string(changed, "op") {
                    Some("add") => {
                        added += 1;
                        DiffOp::Add
                    }
                    Some("del") => {
                        removed += 1;
                        DiffOp::Del
                    }
                    _ => DiffOp::Same,
                };
                rows.push(CodeRow::Line {
                    file: path.clone(),
                    at: changed.get("n").cloned(),
                    number: line_number(changed.get("n")),
                    op,
                    text: string(changed, "text").unwrap_or_default().to_owned(),
                });
            }
        }
    }
    Code {
        rows,
        added,
        removed,
    }
}

fn code_row_view(slot: &str, part: usize, index: usize, entry: &CodeRow) -> El {
    let t = theme();
    match entry {
        CodeRow::File(path) => row()
            .key(format!("code-{slot}-{index}"))
            .w_full()
            .px(t.sp_4)
            .py(t.sp_2)
            .border_sides([0., 0., t.line_w, 0.], t.line)
            .border_layout()
            .child(words(&**path, t.t_meta, t.ink_3)),
        CodeRow::Line {
            number, op, text, ..
        } => {
            let (sign, fill) = match op {
                DiffOp::Add => ("+", Some(t.diff_in)),
                DiffOp::Del => ("-", Some(t.diff_out)),
                DiffOp::Same => (" ", None),
            };
            let code =
                |words: &str, color| rune::text(words.to_owned()).font(t.t_data).color(color);
            let key = format!("code-{slot}-{index}");
            // A line is a button: its name is what it reads.
            let name = button_name(&[number, sign.trim(), text]);
            let base = pressable(key.clone(), &name)
                .justify_start()
                .on_press(move |s: &mut State| s.point_line(part, index))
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
                        // As wide as the words alone: a pin stands after their end.
                        // A scroller's content is at least as wide as it, so the words sit one in.
                        .child(
                            row().child(
                                row()
                                    .key(format!("{key}-words"))
                                    .child(code(text, t.ink).nowrap()),
                            ),
                        ),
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
    let part_id = string(part, "id").unwrap_or_default();
    let t = theme();
    let value = t.kpi();
    let delta = crate::design::Theme::semibold(t.t_meta); // app.css .kpi-delta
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
                    .child(label(c.to_owned(), delta, color))
            });
            let name = button_name(&[of("label"), of("value"), of("change")]);
            let (part, figure_label) = (part_id.to_owned(), of("label").to_owned());
            col()
                .key(format!("figure-{slot}-{index}"))
                .role("button")
                .label(name)
                .focusable(true)
                .press_on_return()
                .on_press(move |s: &mut State| {
                    s.point_at(
                        &part,
                        Some(spots::figure(&figure_label)),
                        figure_label.clone(),
                    )
                })
                .min_w(0.)
                .justify_center()
                .padding(t.sp_3)
                .radius(t.r_sm)
                .border(t.line_w, t.line)
                .border_layout()
                .fill(t.canvas)
                .hover_border(t.line_strong)
                .child(label(of("label").to_owned(), t.t_label, t.ink_3))
                .child(label(of("value").to_owned(), value, t.ink))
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
    let part_id = string(part, "id").unwrap_or_default();
    let items = list(part, "items").iter().enumerate().map(|(index, item)| {
        let of = |field| string(item, field).unwrap_or_default();
        let name = button_name(&[of("title"), of("body")]);
        let (part, id, title) = (
            part_id.to_owned(),
            of("id").to_owned(),
            of("title").to_owned(),
        );
        col()
            .key(format!("item-{slot}-{index}"))
            .role("button")
            .label(name)
            .focusable(true)
            .press_on_return()
            .on_press(move |s: &mut State| s.point_at(&part, Some(spots::item(&id)), title.clone()))
            .w_full()
            .gap(t.sp_1)
            .px(t.sp_4)
            .py(t.sp_3)
            .radius(t.r_sm)
            .border(t.line_w, t.line)
            .border_layout()
            .fill(t.canvas)
            .hover_border(t.line_strong)
            .child(label(of("title").to_owned(), strong(), t.ink))
            .child(label(of("body").to_owned(), t.t_body, t.ink_2))
    });
    col().w_full().gap(t.sp_3).children(items)
}

/// Words in a button: they wrap and are not selected.
fn label(words: String, font: rune::TextStyle, color: rune::Color) -> El {
    text(words).font(font).color(color).wrap().shrink()
}

#[test]
fn a_new_review_round_releases_the_previous_images() {
    let mut shown = Shown::new(std::sync::Arc::new(|| {}));
    for i in 0..10 {
        shown.read(&[crate::local::json(&format!(
            r#"{{"kind":"image","id":"chart","url":"data:image/svg+xml,{i}"}}"#
        ))
        .unwrap()]);
    }
    assert_eq!(shown.pictures.len(), 1);
    shown.read(&[]);
    assert!(shown.pictures.is_empty());
}

#[cfg(test)]
mod picture_tests {
    use super::Shown;

    const MOVING_GIF: &str = "data:image/gif;base64,R0lGODlhAQABAIAAAP8AAAAA/yH5BAAKAAAALAAAAAABAAEAAAICRAEAIfkEAAoAAAAsAAAAAAEAAQAAAgJMAQA7";
    const MOVING_PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAACGFjVEwAAAACAAAAAYSKo+YAAAAaZmNUTAAAAAAAAAABAAAAAQAAAAAAAAAAAGQD6AAAs35jzQAAAAxJREFUeJxj+M/AAAADAQEAyf6S7wAAABpmY1RMAAAAAQAAAAEAAAABAAAAAAAAAAAAZAPoAAAoDYkZAAAAEGZkQVQAAAACeJxjYGD4DwABAwEAaL/t9AAAAABJRU5ErkJggg==";
    const MOVING_WEBP: &str = "data:image/webp;base64,UklGRoQAAABXRUJQVlA4WAoAAAACAAAAAAAAAAAAQU5JTQYAAAAAAAAAAQBBTk1GKAAAAAAAAAAAAAAAAAAAAGQAAAJWUDhMDwAAAC8AAAAABxD9j/4HIqL/AQBBTk1GKAAAAAAAAAAAAAAAAAAAAGQAAABWUDhMDwAAAC8AAAAABxDR//4HIqL/AQA=";
    const ICO: &str = "data:image/x-icon;base64,AAABAAEAAQEAAAAAGAAwAAAAFgAAACgAAAABAAAAAgAAAAEAGAAAAAAABAAAAMQOAADEDgAAAAAAAAAAAAAAAP8AAAAAAA==";
    const AVIF: &str = "data:image/avif;base64,AAAAIGZ0eXBhdmlmAAAAAGF2aWZtaWYxbWlhZk1BMUIAAADrbWV0YQAAAAAAAAAhaGRscgAAAAAAAAAAcGljdAAAAAAAAAAAAAAAAAAAAAAOcGl0bQAAAAAAAQAAAB5pbG9jAAAAAEQAAAEAAQAAAAEAAAETAAAAHwAAAChpaW5mAAAAAAABAAAAGmluZmUCAAAAAAEAAGF2MDFDb2xvcgAAAABqaXBycAAAAEtpcGNvAAAAFGlzcGUAAAAAAAAAEAAAABAAAAAQcGl4aQAAAAADCAgIAAAADGF2MUOBAAwAAAAAE2NvbHJuY2x4AAEADQAGgAAAABdpcG1hAAAAAAAAAAEAAQQBAoMEAAAAJ21kYXQSAAoGGAz/2BCAMhMUAAMMMMQAAHidbEnN198cOOaA";
    const P3: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAABamlDQ1BJQ0MgUHJvZmlsZQAAeJx1kL1Lw1AUxU+rUtA6iA4dHDKJQ9TSCnZxaCsURTBUBatTmn4JbXwkKVJxE1cp+B9YwVlwsIhUcHFwEEQHEd2cOim4aHjel1TaIt7H5f04nHO5XMAbUBkr9gIo6ZaRTMSktdS65HuDh55TqmayqKIsCv79u+vz0fXeT4hZTbt2ENlPXJfOLpd2ngJTf/1d1Z/Jmhr939RBjRkW4JGJlW2LCd4lHjFoKeKq4LzLx4LTLp87npVknPiWWNIKaoa4SSynO/R8B5eKZa21g9jen9VXl8Uc6lHMYRMmGIpQUYEEBeF//NOOP44tcldgUC6PAizKREkRE7LE89ChYRIycQhB6pC4c+t+D637yW1t7xWYbXDOL9raQgM4naGT1dvaeAQYGgBu6kw1VEfqofbmcsD7CTCYAobvKLNh5sIhd3t/DOh74fxjDPAdAnaV868jzu0ahZ+BK/0HFylqvLiAv9gAAAAMSURBVHicYziRkgIAA4gBkaH7qhsAAAAASUVORK5CYII=";
    const SVG_HOLDING_PNG: &str = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'><image href='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC' width='4' height='4'/></svg>";

    /// What the old app's browser shows in `<img>`; Rune draws each only with its option on.
    #[test]
    fn pictures_are_shown_as_the_old_browser_showed_them() {
        let shown = Shown::new(std::sync::Arc::new(|| {}));
        let load = |url: &str| {
            let image = shown.picture(url).image.expect("a data address");
            image.wait().unwrap_or_else(|why| panic!("{why:?}: {url}"));
            image
        };
        for url in [MOVING_GIF, MOVING_PNG, MOVING_WEBP] {
            assert!(load(url).is_animated(), "stands still: {url}");
        }
        // Without a loop extension the browser plays a GIF once.
        let gif = shown.picture(MOVING_GIF);
        assert!(gif.play_once.is_some());
        // The same GIF with an explicit repeat count keeps Rune's own timing.
        let mut repeat = super::data_bytes(MOVING_GIF).unwrap();
        repeat.splice(19..19, *b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x02\0\0");
        let mut looping = shown.picture("");
        looping.load(&shown.images, repeat);
        assert!(looping.play_once.is_none());
        let pixel = |url: &str| {
            load(url)
                .with_mip(0, |_, _, bytes| [bytes[0], bytes[1], bytes[2], bytes[3]])
                .expect("decoded")
        };
        load(ICO);
        load(AVIF);
        // A Mac screenshot is in Display P3: read as sRGB its colours look washed out.
        assert_eq!(load(P3).gamut(), rune::image::ColorGamut::DisplayP3);
        // A picture inside an SVG.
        assert_eq!(pixel(SVG_HOLDING_PNG), [255, 0, 0, 255]);
        // Words inside an SVG, in the faces a chart names.
        for family in ["sans-serif", "serif", "monospace", "Helvetica"] {
            let svg = format!(
                "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='60' height='20'>\
                 <text x='2' y='15' font-family='{family}' font-size='16'>words</text></svg>"
            );
            let inked = load(&svg)
                .with_mip(0, |_, _, bytes| bytes.chunks(4).any(|p| p[3] > 0))
                .expect("decoded");
            assert!(inked, "no words in {family}");
        }
    }
}
