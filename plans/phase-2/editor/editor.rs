#![forbid(unsafe_code)]
use rune::{
    AppSpec, Block, Color, Cx, El, Mark, MarkRange, TextEdit, TextStyle, Tx, col, el, row, text,
    text_input,
};
use std::{fs, path::PathBuf};
#[cfg(test)]
mod tests;
const BODY: &str = include_str!("original.md");
const QUOTE: &str = "Most cancellations happen on day 13.";
fn locate(t: &str) -> Option<usize> {
    let mut matches = t.match_indices(QUOTE);
    let start = matches.next()?.0;
    matches.next().is_none().then_some(start)
}
fn decode(md: &str) -> Option<TextEdit> {
    let (mut plain, mut blocks, mut marks) = (String::new(), vec![], vec![]);
    for (i, line) in md.split('\n').enumerate() {
        if i > 0 {
            plain.push('\n')
        }
        let (block, line) = if let Some(t) = line.strip_prefix("## ") {
            (Block::Heading(2), t)
        } else if let Some(t) = line.strip_prefix("- ") {
            (Block::Bullet(0), t)
        } else {
            (Block::Paragraph, line)
        };
        blocks.push(block);
        for (i, t) in line.split("**").enumerate() {
            if i % 2 == 1 {
                marks.push(MarkRange::new(
                    plain.len()..plain.len() + t.len(),
                    Mark::Bold,
                ));
            }
            plain.push_str(t);
        }
    }
    let edit = TextEdit::from_parts(plain, marks, blocks).rich();
    (encode(&edit)?.as_str() == md).then_some(edit)
}
fn encode(e: &TextEdit) -> Option<String> {
    let mut out = String::new();
    let mut offset = 0;
    for (i, line) in e.text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n')
        }
        out.push_str(match e.blocks().get(i)? {
            Block::Heading(2) => "## ",
            Block::Bullet(0) => "- ",
            Block::Paragraph => "",
            _ => return None,
        });
        for (j, c) in line.char_indices() {
            let pos = offset + j;
            for m in e.marks() {
                if m.mark != Mark::Bold {
                    return None;
                }
                if m.start == pos {
                    out.push_str("**")
                }
            }
            out.push(c);
            for m in e.marks() {
                if m.end == pos + c.len_utf8() {
                    out.push_str("**")
                }
            }
        }
        offset += line.len() + 1;
    }
    Some(out)
}
struct Doc {
    edit: TextEdit,
    path: PathBuf,
    note: &'static str,
    remote: bool,
    base: String,
}
impl Doc {
    fn new() -> Self {
        Self {
            edit: decode(BODY).unwrap(),
            path: "draft.md".into(),
            note: "Local draft",
            remote: false,
            base: BODY.into(),
        }
    }
    fn check_revision(&mut self) {
        self.remote = fs::read_to_string(&self.path).is_ok_and(|t| t != self.base);
    }
    fn act(&mut self, label: &str, tx: &mut Tx) {
        let e = &mut self.edit;
        match label {
            "Find passage" | "Move up" => {
                let Some(k) = locate(&e.text) else {
                    self.note = "Reattach comment";
                    return;
                };
                if label == "Move up" {
                    let start = e.text[..k].rfind('\n').map_or(0, |n| n + 1);
                    if start == 0 {
                        return;
                    }
                    let prev = e.text[..start - 1].rfind('\n').map_or(0, |n| n + 1);
                    let end = e.text[start..].find('\n').map(|n| start + n);
                    let size = e.text.len();
                    let mut blocks = e.blocks().to_vec();
                    let row = e.text[..start].matches('\n').count();
                    if matches!(blocks[row - 1], Block::Heading(_))
                        || matches!(blocks[row], Block::Heading(_))
                    {
                        self.note = "Moving across headings is unsupported";
                        return;
                    }
                    blocks.swap(row - 1, row);
                    e.undo_group(|edit| {
                        if end.is_none() {
                            edit.set_caret(size);
                            edit.insert("\n");
                        }
                        edit.set_selection(start, end.unwrap_or(size) + 1);
                        if edit.drag_selection_to(prev, false) {
                            if end.is_none() {
                                edit.set_selection(size, size + 1);
                                edit.insert("");
                            }
                            for (i, block) in blocks.iter().enumerate() {
                                if edit.blocks().get(i) != Some(block) {
                                    let at = if i == 0 {
                                        0
                                    } else {
                                        edit.text.match_indices('\n').nth(i - 1).unwrap().0 + 1
                                    };
                                    edit.set_caret(at);
                                    edit.set_block(*block);
                                }
                            }
                        }
                    });
                }
                if let Some(at) = locate(&e.text) {
                    e.set_selection(at, at + QUOTE.len());
                }
            }
            "Undo" => {
                e.undo();
            }
            "Redo" => {
                e.redo();
            }
            "Bold" => e.toggle_mark(Mark::Bold),
            "Save" => {
                if self.remote || fs::read_to_string(&self.path).is_ok_and(|t| t != self.base) {
                    self.remote = true;
                    return;
                }
                let Some(md) = encode(e) else {
                    self.note = "Unsupported formatting";
                    return;
                };
                if !decode(&md).is_some_and(|d| {
                    d.text == e.text && d.blocks() == e.blocks() && d.marks() == e.marks()
                }) {
                    self.note = "Cannot round-trip";
                    return;
                }
                self.note = if fs::write(&self.path, &md).is_ok() {
                    self.base = md;
                    "Saved"
                } else {
                    "Save failed"
                };
                return;
            }
            "Reopen" => {
                if let Some((md, next)) = fs::read_to_string(&self.path)
                    .ok()
                    .and_then(|s| decode(&s).map(|d| (s, d)))
                {
                    self.base = md;
                    self.remote = false;
                    *e = next;
                    self.note = "Reopened"
                } else {
                    self.note = "Cannot open draft"
                }
                return;
            }
            "Incoming edit" => {
                if !self.remote
                    && fs::write(
                        &self.path,
                        self.base.replace("Not yet.", "Review tomorrow."),
                    )
                    .is_ok()
                {
                    self.check_revision();
                }
                return;
            }
            _ => return,
        }
        self.note = "Local draft";
        tx.focus("editor", false);
    }
}
fn button(label: &'static str) -> El {
    el().key(label)
        .role("button")
        .label(label)
        .focusable(true)
        .px(13.)
        .py(9.)
        .radius(7.)
        .fill(Color::srgb(0xe1ece7))
        .child(
            text(label)
                .font(TextStyle::new(14., 600.))
                .color(Color::srgb(0x185444)),
        )
        .on_press(move |s: &mut Doc, tx: &mut Tx| s.act(label, tx))
}
fn view(s: &Doc, _: &mut Cx<Doc>) -> El {
    let ink = Color::srgb(0x232826);
    let para = |t: &'static str| {
        text(t)
            .wrap()
            .w_full()
            .font(TextStyle::new(15., 400.))
            .color(ink)
    };
    let mut tools = row().gap(8.).w_full();
    for name in ["Bold", "Undo", "Redo", "Save", "Reopen", "Incoming edit"] {
        tools = tools.child(button(name))
    }
    col()
        .w_full()
        .h_full()
        .padding(32.)
        .gap(21.)
        .fill(Color::srgb(0xf8f8f5))
        .child(para("KNOWLEDGE    /    PRODUCT"))
        .child(
            text("Should trials be 10 days?")
                .font(TextStyle::new(29., 650.))
                .color(ink),
        )
        .child(tools)
        .child(para(if s.remote {
            "Newer version on disk. Save paused. Reopen discards local edits."
        } else {
            s.note
        }))
        .child(
            row()
                .w_full()
                .gap(20.)
                .child(
                    col()
                        .grow(1.)
                        .w(0.)
                        .padding(20.)
                        .radius(12.)
                        .fill(Color::srgb(0xffffff))
                        .child(
                            rune::auto_grow(
                                text_input(&s.edit, TextStyle::new(16., 400.))
                                    .key("editor")
                                    .label("Trial document")
                                    .color(ink)
                                    .w_full()
                                    .return_inserts_newline(true)
                                    .on_edit(|s: &mut Doc| &mut s.edit)
                                    .on_input_change(|s: &mut Doc, _: &mut Tx| {
                                        s.note = "Local draft"
                                    }),
                                18,
                                18,
                            )
                            .key("page"),
                        ),
                )
                .child(
                    col()
                        .w(224.)
                        .gap(14.)
                        .child(para("Growth   ·   Comment"))
                        .child(para("About 1 in 5. This line should say so."))
                        .child(para(if locate(&s.edit.text).is_some() {
                            QUOTE
                        } else {
                            "Reattach comment"
                        }))
                        .child(button("Find passage"))
                        .child(button("Move up")),
                ),
        )
}
fn main() {
    rune::run(AppSpec::new(
        "HyperIdle · Knowledge",
        (960., 740.),
        Doc::new,
        view,
    ));
}
