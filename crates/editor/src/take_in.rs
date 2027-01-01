//! A colleague's changes put into the open document: a three-way merge of its blocks, a table as
//! one of them, then the caret and the steps to undo moved along.

use std::collections::{HashMap, HashSet};
use std::mem::{Discriminant, discriminant};
use std::ops::Range;
use std::rc::Rc;

use hyperidle_domain::merge::{From, merge};

use crate::{
    Block, Editor, Frame, Hold, Kind, ListKind, Pos, Run, Selection, UndoDiff, parse, write,
};

/// What makes two blocks the same, whichever document they are in: no container ids, and none of
/// what a whole list shares, which is merged on its own.
#[derive(Clone, PartialEq)]
struct Sig {
    kind: Kind,
    runs: Vec<Run>,
    /// Each container's sort, and whether it is a ticked item.
    frames: Vec<(Discriminant<Frame>, bool)>,
}

/// Which container it is, and which of the lists.
type Sort = (Discriminant<Frame>, Option<Discriminant<ListKind>>);

fn sort(frame: &Frame) -> Sort {
    let list = match frame {
        Frame::List { kind, .. } => Some(discriminant(kind)),
        _ => None,
    };
    (discriminant(frame), list)
}

fn sig(block: &Block, depth: usize) -> Sig {
    Sig {
        kind: block.kind.clone(),
        runs: block.runs.clone(),
        frames: block.path[depth..]
            .iter()
            .map(|f| {
                let ticked = matches!(f, Frame::Item { checked: true, .. });
                (discriminant(f), ticked)
            })
            .collect(),
    }
}

/// The words of the base's blocks, which need no reading again.
type Known<'a> = HashSet<(&'a Kind, &'a [Run])>;

/// Mine with what Markdown cannot say taken off, so that a block I only added such a thing to
/// counts as unchanged.
fn said(block: &Block, known: &Known, depth: usize) -> Sig {
    let mut out = sig(block, depth);
    // A table cell is written as a bare line, whatever its block is and stands in.
    let cell = table_at(&block.path);
    if let Some(table) = cell {
        out.frames.truncate((table + 3).saturating_sub(depth));
    }
    let cell = cell.is_some();
    if cell || !known.contains(&(&block.kind, block.runs.as_slice())) {
        let mut alone = Block {
            path: Vec::new(),
            ..block.clone()
        };
        if cell {
            alone.kind = Kind::Paragraph;
        }
        if let [read] = parse::parse(&write::write(&[Rc::new(alone)])).0.as_slice() {
            (out.kind, out.runs) = (read.kind.clone(), read.runs.clone());
        }
    }
    out
}

fn table_at(path: &[Frame]) -> Option<usize> {
    path.iter().position(|f| matches!(f, Frame::Table(_)))
}

/// The blocks of a document in the pieces it is merged by.
fn units(blocks: &[Rc<Block>]) -> Vec<Range<usize>> {
    let table = |b: &Block| table_at(&b.path).map(|d| b.path[d].id());
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        match out.last_mut() {
            Some(last) if table(block).is_some() && table(block) == table(&blocks[last.start]) => {
                last.end = i + 1;
            }
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// How much two texts have the same at their start and at their end, in bytes of whole letters.
fn ends(a: &str, b: &str) -> (usize, usize) {
    let start: usize = a
        .chars()
        .zip(b.chars())
        .take_while(|(x, y)| x == y)
        .map(|c| c.0.len_utf8())
        .sum();
    let end = a[start..]
        .chars()
        .rev()
        .zip(b[start..].chars().rev())
        .take_while(|(x, y)| x == y)
        .map(|c| c.0.len_utf8())
        .sum();
    (start, end)
}

fn alike_blocks(a: &Sig, b: &Sig) -> Option<usize> {
    let text = |s: &Sig| s.runs.iter().map(|r| r.text.as_str()).collect::<String>();
    let (x, y) = (text(a), text(b));
    // Two who write into the same empty line both keep their words.
    if x.is_empty() && a.kind == Kind::Paragraph {
        return None;
    }
    let (start, end) = ends(&x, &y);
    // The same start counts double: a joined or split block goes on as its first part.
    let shared = start * 2 + end;
    let close = x == y || shared > 0 && shared * 2 >= x.len().min(y.len());
    Some(if close { shared + 1 } else { 0 })
}

/// Whether the words of one piece stand in another.
fn within(part: &Vec<Sig>, whole: &Vec<Sig>) -> bool {
    let text = |u: &[Sig]| -> String {
        u.iter()
            .flat_map(|s| s.runs.iter().map(|r| r.text.as_str()))
            .collect()
    };
    let (part, whole) = (text(part), text(whole));
    !part.trim().is_empty() && whole.contains(part.trim())
}

fn is_table(unit: &[Sig]) -> bool {
    let table = discriminant(&Frame::Table(0));
    unit[0].frames.iter().any(|f| f.0 == table)
}

fn alike(a: &Vec<Sig>, b: &Vec<Sig>) -> Option<usize> {
    match (is_table(a), is_table(b)) {
        (false, false) => alike_blocks(&a[0], &b[0]),
        (true, true) => Some(1 + a.iter().filter(|s| b.contains(s)).count()),
        _ => None,
    }
}

/// Which of `to` each of `from` became.
fn counterparts<T: PartialEq>(
    from: &[T],
    to: &[T],
    alike: impl Fn(&T, &T) -> Option<usize>,
) -> Vec<Option<usize>> {
    let mut out = vec![None; from.len()];
    for piece in merge(from, from, to, alike, |_, _| false) {
        if let Some(i) = piece.base {
            out[i] = piece.theirs;
        }
    }
    out
}

/// A block of the merged document, and where it stands in each of the three.
struct Out {
    block: Block,
    base: Option<usize>,
    mine: Option<usize>,
    theirs: Option<usize>,
    /// Blocks of one table share it.
    unit: usize,
}

struct Docs {
    base: Vec<Rc<Block>>,
    mine: Vec<Rc<Block>>,
    theirs: Vec<Rc<Block>>,
}

/// A table as rows of cells, each the blocks it holds.
type Grid = Vec<Vec<Range<usize>>>;

fn grid(blocks: &[Rc<Block>], unit: Range<usize>) -> Grid {
    let d = table_at(&blocks[unit.start].path).expect("a table");
    let id = |i: usize, depth: usize| blocks[i].path.get(depth).map(Frame::id);
    let mut rows: Grid = Vec::new();
    for i in unit.clone() {
        let first = i == unit.start;
        if first || id(i, d + 1) != id(i - 1, d + 1) {
            rows.push(Vec::new());
        }
        let row = rows.last_mut().expect("a row");
        match row.last_mut() {
            Some(cell) if id(i, d + 2) == id(i - 1, d + 2) => cell.end = i + 1,
            _ => row.push(i..i + 1),
        }
    }
    rows
}

fn width(grid: &Grid) -> Option<usize> {
    let wide = grid[0].len();
    grid.iter().all(|row| row.len() == wide).then_some(wide)
}

/// What each cell of a table says, read with `read`.
fn values(
    blocks: &[Rc<Block>],
    grid: &Grid,
    read: impl Fn(&Block, usize) -> Sig,
) -> Vec<Vec<Vec<Sig>>> {
    let depth = table_at(&blocks[grid[0][0].start].path).expect("a table") + 3;
    grid.iter()
        .map(|row| {
            row.iter()
                .map(|cell| {
                    // A cell without words is written empty, whatever it holds.
                    if cell.clone().all(|i| blocks[i].is_empty()) {
                        return Vec::new();
                    }
                    cell.clone().map(|i| read(&blocks[i], depth)).collect()
                })
                .collect()
        })
        .collect()
}

/// The rows or columns of the merged table: where each is in the base and in the table that
/// changed shape. A base line that table lost stays when the other side wrote in it.
fn axis(
    map: &[Option<usize>],
    len: usize,
    written: impl Fn(usize) -> bool,
) -> Vec<(Option<usize>, Option<usize>)> {
    let mut out: Vec<(Option<usize>, Option<usize>)> = (0..len)
        .map(|s| (map.iter().position(|&m| m == Some(s)), Some(s)))
        .collect();
    let mut after = 0;
    for (b, to) in map.iter().enumerate() {
        match to {
            Some(s) => after = out.iter().position(|line| line.1 == Some(*s)).unwrap_or(0) + 1,
            None if written(b) => {
                out.insert(after, (Some(b), None));
                after += 1;
            }
            None => {}
        }
    }
    out
}

impl Docs {
    /// A table both changed, cell by cell; `None` when both changed its shape.
    fn table(
        &self,
        base: Range<usize>,
        mine: Range<usize>,
        theirs: Range<usize>,
        known: &Known,
        next_id: &mut u32,
    ) -> Option<Vec<Out>> {
        let (bg, mg, tg) = (
            grid(&self.base, base),
            grid(&self.mine, mine),
            grid(&self.theirs, theirs),
        );
        let shape = |g: &Grid| Some((g.len(), width(g)?));
        let (bs, ms, ts) = (shape(&bg)?, shape(&mg)?, shape(&tg)?);
        if ms != bs && ts != bs {
            return None;
        }
        // The shaped side gives the rows and columns; the other wrote in cells of the base's.
        let swap = ts != bs;
        let (sd, sg, od, og) = if swap {
            (&self.theirs, &tg, &self.mine, &mg)
        } else {
            (&self.mine, &mg, &self.theirs, &tg)
        };
        let mine_says = |block: &Block, depth: usize| said(block, known, depth);
        let b = values(&self.base, &bg, sig);
        let m = values(&self.mine, &mg, mine_says);
        let t = values(&self.theirs, &tg, sig);
        let (s, o) = if swap { (t, m) } else { (m, t) };
        let same_cells = |a: &Vec<&Vec<Sig>>, b: &Vec<&Vec<Sig>>| {
            Some(a.iter().filter(|cell| b.contains(cell)).count())
        };
        let lines = |g: &[Vec<Vec<Sig>>], across: bool| -> usize {
            if across { g[0].len() } else { g.len() }
        };
        let map = |across: bool| {
            let (was, is) = (lines(&b, across), lines(&s, across));
            if was == is {
                return (0..was).map(Some).collect::<Vec<_>>();
            }
            fn cut(g: &[Vec<Vec<Sig>>], across: bool) -> Vec<Vec<&Vec<Sig>>> {
                if across {
                    (0..g[0].len())
                        .map(|c| g.iter().map(|row| &row[c]).collect())
                        .collect()
                } else {
                    g.iter().map(|row| row.iter().collect()).collect()
                }
            }
            counterparts(&cut(&b, across), &cut(&s, across), same_cells)
        };
        let wrote = |r: usize, c: usize| o[r][c] != b[r][c];
        let rows = axis(&map(false), s.len(), |r| (0..bs.1).any(|c| wrote(r, c)));
        let cols = axis(&map(true), s[0].len(), |c| (0..bs.0).any(|r| wrote(r, c)));

        let first = &sd[sg[0][0].start].path;
        let d = table_at(first).expect("a table");
        let mut new_id = || {
            *next_id += 1;
            *next_id
        };
        let mut out = Vec::new();
        for (r, &(br, sr)) in rows.iter().enumerate() {
            let row = match sr {
                Some(sr) => sd[sg[sr][0].start].path[d + 1],
                None => Frame::Row(new_id()),
            };
            for &(bc, sc) in &cols {
                let here = br.zip(bc);
                let shaped = sr.zip(sc);
                let take_other = here.filter(|&(br, bc)| {
                    shaped.is_none_or(|(sr, sc)| {
                        // Mine wins a cell both wrote in.
                        wrote(br, bc) && (swap || s[sr][sc] == b[br][bc])
                    })
                });
                let mut cell = match shaped {
                    Some((sr, sc)) => sd[sg[sr][sc].start].path[d + 2],
                    None => {
                        let column = sc.map(|sc| sd[sg[0][sc].start].path[d + 2]);
                        let align = match column {
                            Some(Frame::Cell { align, .. }) => align,
                            _ => Default::default(),
                        };
                        Frame::Cell {
                            id: new_id(),
                            header: false,
                            align,
                            merged: false,
                        }
                    }
                };
                if let Frame::Cell { header, .. } = &mut cell {
                    *header = r == 0;
                }
                let mut path = first[..=d].to_vec();
                path.extend([row, cell]);
                let (from, doc) = match (take_other, shaped) {
                    (Some((br, bc)), _) => (Some(og[br][bc].clone()), od),
                    (None, Some((sr, sc))) => (Some(sg[sr][sc].clone()), sd),
                    (None, None) => (None, sd),
                };
                let base = here.map(|(r, c)| bg[r][c].clone());
                let shaped = shaped.map(|(r, c)| sg[r][c].clone());
                let other = here.map(|(r, c)| og[r][c].clone());
                let (mine, theirs) = if swap {
                    (other, shaped)
                } else {
                    (shaped, other)
                };
                let count = from.as_ref().map_or(1, ExactSizeIterator::len);
                for k in 0..count {
                    let at = |range: &Option<Range<usize>>| {
                        range.as_ref().and_then(|r| r.clone().nth(k))
                    };
                    let block = match at(&from) {
                        Some(i) => {
                            let mut block = (*doc[i]).clone();
                            let deeper = block.path.split_off(table_at(&block.path)? + 3);
                            block.path = path.iter().copied().chain(deeper).collect();
                            block
                        }
                        None => Block::new(path.clone(), Kind::Paragraph),
                    };
                    out.push(Out {
                        block,
                        base: at(&base),
                        mine: at(&mine),
                        theirs: at(&theirs),
                        unit: 0,
                    });
                }
            }
        }
        Some(out)
    }

    /// The merged blocks, still with the container ids of the side each came from.
    fn merged(&self, next_id: &mut u32) -> Vec<Out> {
        let (bu, mu, tu) = (units(&self.base), units(&self.mine), units(&self.theirs));
        let known: Known = self
            .base
            .iter()
            .map(|b| (&b.kind, b.runs.as_slice()))
            .collect();
        let plain = |units: &[Range<usize>], blocks: &[Rc<Block>]| -> Vec<Vec<Sig>> {
            let unit = |r: &Range<usize>| r.clone().map(|i| sig(&blocks[i], 0)).collect();
            units.iter().map(unit).collect()
        };
        let mine: Vec<Vec<Sig>> = mu
            .iter()
            .map(|r| r.clone().map(|i| said(&self.mine[i], &known, 0)).collect())
            .collect();
        let base = plain(&bu, &self.base);
        let theirs = plain(&tu, &self.theirs);

        let mut out = Vec::new();
        let pieces = merge(&base, &mine, &theirs, alike, within);
        for (unit, piece) in pieces.into_iter().enumerate() {
            let b = piece.base.map(|i| bu[i].clone());
            let m = piece.mine.map(|i| mu[i].clone());
            let t = piece.theirs.map(|i| tu[i].clone());
            if piece.both
                && piece.mine.is_some_and(|i| is_table(&mine[i]))
                && let (Some(b), Some(m), Some(t)) = (b.clone(), m.clone(), t.clone())
                && let Some(table) = self.table(b, m, t, &known, next_id)
            {
                out.extend(table.into_iter().map(|o| Out { unit, ..o }));
                continue;
            }
            let (own, sigs, doc) = match piece.from {
                From::Mine => (m.clone(), piece.mine.map(|i| &mine[i]), &self.mine),
                From::Theirs => (t.clone(), piece.theirs.map(|i| &theirs[i]), &self.theirs),
            };
            let (own, sigs) = (own.expect("a unit"), sigs.expect("a unit"));
            let matched =
                |range: &Option<Range<usize>>, other: Option<&Vec<Sig>>| match (range, other) {
                    (Some(range), Some(other)) => {
                        let to = match (sigs.len(), other.len()) {
                            (1, 1) => vec![Some(0)],
                            _ => counterparts(sigs, other, alike_blocks),
                        };
                        to.into_iter().map(|j| j.map(|j| range.start + j)).collect()
                    }
                    _ => vec![None; sigs.len()],
                };
            let bases = matched(&b, piece.base.map(|i| &base[i]));
            let mines = matched(&m, piece.mine.map(|i| &mine[i]));
            let theirses = matched(&t, piece.theirs.map(|i| &theirs[i]));
            for (k, i) in own.enumerate() {
                out.push(Out {
                    block: (*doc[i]).clone(),
                    base: bases[k],
                    mine: mines[k],
                    theirs: theirses[k],
                    unit,
                });
            }
        }
        out
    }

    /// What each container says of itself, merged three ways and put on the blocks, and whether
    /// that is a change.
    fn attributes(&self, out: &mut [Out]) -> Vec<Vec<(Frame, bool)>> {
        // My lists of one item: Markdown cannot say whether such a list is loose.
        let mut items: HashMap<u32, HashSet<u32>> = HashMap::new();
        for block in &self.mine {
            for pair in block.path.windows(2) {
                if matches!(pair[0], Frame::List { .. }) {
                    items.entry(pair[0].id()).or_default().insert(pair[1].id());
                }
            }
        }
        let values: Vec<Vec<(Frame, bool)>> = out
            .iter()
            .map(|o| {
                let at = |doc: &[Rc<Block>], i: Option<usize>, d: usize, like: &Frame| {
                    let frame = *doc[i?].path.get(d)?;
                    (discriminant(&frame) == discriminant(like)).then(|| with_id(frame, 0))
                };
                o.block
                    .path
                    .iter()
                    .enumerate()
                    .map(|(d, frame)| {
                        let base = at(&self.base, o.base, d, frame);
                        let value = match (
                            at(&self.mine, o.mine, d, frame),
                            at(&self.theirs, o.theirs, d, frame),
                        ) {
                            (Some(mut m), Some(t)) => {
                                // A stale flag of a list that cannot say it is no change.
                                if let (
                                    Frame::List { tight, .. },
                                    Some(Frame::List { tight: was, .. }),
                                    Some(i),
                                ) = (&mut m, base, o.mine)
                                    && items[&self.mine[i].path[d].id()].len() == 1
                                {
                                    *tight = was;
                                }
                                three_way(base, m, t)
                            }
                            _ => with_id(*frame, 0),
                        };
                        (value, base.is_some_and(|b| b != value))
                    })
                    .collect()
            })
            .collect();
        for (o, values) in out.iter_mut().zip(&values) {
            for (frame, (value, _)) in o.block.path.iter_mut().zip(values) {
                *frame = with_id(*value, frame.id());
            }
        }
        values
    }

    /// Gives the merged blocks their containers: neighbours share one exactly where the side that
    /// changed that says so.
    fn contain(&self, out: &mut [Out], next_id: &mut u32) {
        let attributes = self.attributes(out);

        // Their containers that are also mine take my ids.
        let mut ours: HashMap<u32, u32> = HashMap::new();
        let mut claimed = HashSet::new();
        for o in out.iter() {
            let (Some(m), Some(t)) = (o.mine, o.theirs) else {
                continue;
            };
            for (a, b) in self.mine[m].path.iter().zip(&self.theirs[t].path) {
                if discriminant(a) == discriminant(b)
                    && !ours.contains_key(&b.id())
                    && claimed.insert(a.id())
                {
                    ours.insert(b.id(), a.id());
                }
            }
        }

        let together: Vec<usize> = out
            .windows(2)
            .map(|pair| {
                let (u, v) = (&pair[0], &pair[1]);
                let named = |o: &Out| -> Vec<Frame> {
                    let name = |f: &Frame| with_id(*f, *ours.get(&f.id()).unwrap_or(&f.id()));
                    o.block.path.iter().map(name).collect()
                };
                if u.unit == v.unit {
                    return shared(&u.block.path, &v.block.path);
                }
                // A side has a say only on blocks that stand as they do in it.
                let stands = |a: &Block, b: &Block| {
                    a.path.len() == b.path.len()
                        && a.path.iter().zip(&b.path).all(|(a, b)| sort(a) == sort(b))
                };
                let side = |doc: &[Rc<Block>], i: Option<usize>, j: Option<usize>| {
                    let (a, b) = (&doc[i?], &doc[j?]);
                    (stands(a, &u.block) && stands(b, &v.block)).then(|| shared(&a.path, &b.path))
                };
                let base = u
                    .base
                    .zip(v.base)
                    .map(|(i, j)| shared(&self.base[i].path, &self.base[j].path));
                let mine = side(&self.mine, u.mine, v.mine);
                let theirs = side(&self.theirs, u.theirs, v.theirs);
                match (mine, theirs) {
                    (Some(m), Some(t)) if base == Some(m) => t,
                    (Some(m), _) => m,
                    (None, Some(t)) => t,
                    (None, None) => shared(&named(u), &named(v)),
                }
            })
            .collect();

        let mut used = HashSet::new();
        let mut before: Vec<Frame> = Vec::new();
        for (i, o) in out.iter_mut().enumerate() {
            let mut joined = if i == 0 { 0 } else { together[i - 1] };
            for (d, frame) in o.block.path.iter_mut().enumerate() {
                if d < joined
                    && before
                        .get(d)
                        .is_some_and(|b| discriminant(b) == discriminant(frame))
                {
                    *frame = with_id(*frame, before[d].id());
                    continue;
                }
                joined = 0;
                let mut id = *ours.get(&frame.id()).unwrap_or(&frame.id());
                if !used.insert(id) {
                    *next_id += 1;
                    id = *next_id;
                    used.insert(id);
                }
                *frame = with_id(*frame, id);
            }
            before.clone_from(&o.block.path);
        }

        // One value for each container: a changed one where there is any.
        let mut chosen: HashMap<u32, (Frame, bool)> = HashMap::new();
        for (o, values) in out.iter().zip(&attributes) {
            for (frame, &(value, changed)) in o.block.path.iter().zip(values) {
                let kept = chosen.entry(frame.id()).or_insert((value, changed));
                if changed && !kept.1 {
                    *kept = (value, changed);
                }
            }
        }
        for o in out {
            for frame in &mut o.block.path {
                *frame = with_id(chosen[&frame.id()].0, frame.id());
            }
        }
    }
}

/// A container's sort and what it says, merged; a list's kind and looseness each on its own.
fn three_way(base: Option<Frame>, mine: Frame, theirs: Frame) -> Frame {
    match (base, mine, theirs) {
        (
            Some(Frame::List {
                kind: base_kind,
                tight: base_tight,
                ..
            }),
            Frame::List { id, kind, tight },
            Frame::List {
                kind: their_kind,
                tight: their_tight,
                ..
            },
        ) => Frame::List {
            id,
            kind: if kind == base_kind { their_kind } else { kind },
            tight: if tight == base_tight {
                their_tight
            } else {
                tight
            },
        },
        _ if base == Some(mine) => theirs,
        _ => mine,
    }
}

fn with_id(mut frame: Frame, to: u32) -> Frame {
    match &mut frame {
        Frame::Quote(id) | Frame::Table(id) | Frame::Row(id) => *id = to,
        Frame::List { id, .. } | Frame::Item { id, .. } | Frame::Cell { id, .. } => *id = to,
    }
    frame
}

/// The blocks, with the empty line an item must begin with where its own went.
fn filled(out: Vec<Out>) -> (Vec<Block>, Vec<Option<usize>>) {
    let (mut blocks, mut from) = (Vec::<Block>::new(), Vec::new());
    let mut items = HashSet::new();
    for o in out {
        for (d, frame) in o.block.path.iter().enumerate() {
            let begins = matches!(frame, Frame::Item { .. }) && items.insert(frame.id());
            if begins && (o.block.path.len() > d + 1 || o.block.kind != Kind::Paragraph) {
                blocks.push(Block::new(o.block.path[..=d].to_vec(), Kind::Paragraph));
                from.push(None);
            }
        }
        blocks.push(o.block);
        from.push(o.mine);
    }
    if blocks
        .last()
        .is_none_or(|b| b.kind != Kind::Paragraph || !b.path.is_empty())
    {
        blocks.push(Block::new(Vec::new(), Kind::Paragraph));
        from.push(None);
    }
    (blocks, from)
}

/// Whether block `i` of mine is an empty line that the Markdown does not hold: one in no
/// container, or further down in its quote or item.
fn unsaid(mine: &[Rc<Block>], i: usize) -> bool {
    let block = &mine[i];
    let before = i.checked_sub(1).map(|b| &mine[b].path);
    block.is_empty()
        && block.kind == Kind::Paragraph
        && table_at(&block.path).is_none()
        && block
            .path
            .last()
            .is_none_or(|own| before.is_some_and(|path| path.iter().any(|f| f.id() == own.id())))
}

/// Without the empty line every document is given at its end.
fn said_in(mut blocks: Vec<Rc<Block>>) -> Vec<Rc<Block>> {
    blocks.pop_if(|b| b.is_empty() && b.kind == Kind::Paragraph && b.path.is_empty());
    blocks
}

/// Puts each such line back after what it followed, in the containers it shares with that and no
/// other, so that it neither splits nor keeps open what the sides say.
fn put_back(said: Vec<Out>, lines: Vec<(usize, Out)>) -> Vec<Out> {
    let mut out = Vec::with_capacity(said.len() + lines.len());
    let mut lines = lines.into_iter().peekable();
    let mut said = said.into_iter().peekable();
    let mut before: Vec<Frame> = Vec::new();
    for i in 0.. {
        while let Some((_, mut line)) = lines.next_if(|line| line.0 == i) {
            let after = said.peek().map_or(&[][..], |o| &o.block.path);
            let between = shared(&before, after);
            let mut keep = shared(&before, &line.block.path).max(between);
            while keep > 0
                && matches!(
                    before[keep - 1],
                    Frame::List { .. } | Frame::Table(_) | Frame::Row(_)
                )
            {
                if between >= keep && matches!(before[keep - 1], Frame::List { .. }) {
                    keep += 1;
                } else {
                    keep -= 1;
                }
            }
            line.block.path = before[..keep].to_vec();
            out.push(line);
        }
        let Some(next) = said.next() else {
            break;
        };
        before.clone_from(&next.block.path);
        out.push(next);
    }
    out
}

/// Where the caret of a block that is gone goes: the end of what stands before it.
fn nearest(at: Pos, map: &[Option<usize>], new: &[Rc<Block>]) -> Pos {
    let before = map[..at.block.min(map.len())].iter().rev().find_map(|&j| j);
    match before {
        Some(j) => Pos::new(j, new[j].len()),
        None => {
            let after = map.get(at.block..).and_then(|m| m.iter().find_map(|&j| j));
            Pos::new(after.unwrap_or(0), 0)
        }
    }
}

/// The same letter in a block whose words may have changed.
fn moved(offset: usize, was: &Block, is: &Block) -> usize {
    let (was, is) = (was.text(), is.text());
    let (start, end) = ends(&was, &is);
    let mut to = if offset <= start {
        offset
    } else if offset >= was.len() - end {
        is.len() - was.len().saturating_sub(offset)
    } else {
        offset.min(is.len() - end)
    };
    to = to.min(is.len());
    while !is.is_char_boundary(to) {
        to -= 1;
    }
    to
}

/// Whether every container is one stretch of blocks that agree about it, every item begins with a
/// line, and the document ends with one.
fn sound(blocks: &[Rc<Block>]) -> bool {
    let last = blocks.last();
    if last.is_none_or(|b| b.kind != Kind::Paragraph || !b.path.is_empty()) {
        return false;
    }
    let mut seen: HashMap<u32, &[Frame]> = HashMap::new();
    let mut open: &[Frame] = &[];
    for block in blocks {
        let shared = shared(open, &block.path);
        for (d, frame) in block.path.iter().enumerate() {
            let holds = &block.path[..=d];
            let first = d >= shared;
            let begins = first && matches!(frame, Frame::Item { .. });
            if begins && (block.path.len() > d + 1 || block.kind != Kind::Paragraph) {
                return false;
            }
            match seen.insert(frame.id(), holds) {
                Some(before) if first || before != holds => return false,
                _ => {}
            }
        }
        open = &block.path;
    }
    true
}

/// How many containers two blocks share.
fn shared(a: &[Frame], b: &[Frame]) -> usize {
    a.iter()
        .zip(b)
        .take_while(|(a, b)| a.id() == b.id())
        .count()
}

/// Moves the steps of one stack, the nearest first, from the text `old` to the text `new`, where
/// `map` says which block of `new` each block of `old` is, unchanged. A step that would touch what
/// changed is dropped with all beyond it.
fn rebase(
    stack: &mut Vec<UndoDiff>,
    mut old: Vec<Rc<Block>>,
    mut new: Vec<Rc<Block>>,
    mut map: Vec<Option<usize>>,
    changed: &HashSet<u32>,
) {
    for i in (0..stack.len()).rev() {
        let step = &mut stack[i];
        let (start, len) = (step.start, step.new_len);
        let to = if len > 0 {
            map[start].filter(|&to| (0..len).all(|k| map[start + k] == Some(to + k)))
        } else if start == 0 {
            Some(0)
        } else {
            map[start - 1]
                .map(|j| j + 1)
                .or_else(|| map.get(start).copied().flatten())
        };
        let touches = step
            .old_blocks
            .iter()
            .chain(&old[start..start + len])
            .any(|b| b.path.iter().any(|f| changed.contains(&f.id())));
        let Some(to) = to.filter(|_| !touches) else {
            stack.drain(..=i);
            return;
        };
        let back = step.old_blocks.len();
        // What it brings back has to meet its neighbours as it did before.
        let seams = |doc: &[Rc<Block>], at: usize, len: usize| {
            // No neighbour shares nothing.
            let seam = |i: usize, j: Option<&Rc<Block>>| {
                doc.get(i)
                    .zip(j)
                    .map_or(0, |(a, b)| shared(&a.path, &b.path))
            };
            (
                at.checked_sub(1)
                    .map_or(0, |i| seam(i, step.old_blocks.first())),
                seam(at + len, step.old_blocks.last()),
            )
        };
        if seams(&old, start, len) != seams(&new, to, len) {
            stack.drain(..=i);
            return;
        }
        old.splice(start..start + len, step.old_blocks.iter().cloned());
        new.splice(to..to + len, step.old_blocks.iter().cloned());
        if !sound(&new) {
            stack.drain(..=i);
            return;
        }
        let shift = |j: Option<usize>| j.map(|j| if j < to { j } else { j + back - len });
        map = map[..start]
            .iter()
            .map(|&j| shift(j))
            .chain((0..back).map(|k| Some(to + k)))
            .chain(map[start + len..].iter().map(|&j| shift(j)))
            .collect();
        step.start = to;
        let place = |p: Pos| match map.get(p.block).copied().flatten() {
            Some(j) => Pos::new(j, p.offset),
            None => nearest(p, &map, &new),
        };
        let kept = map.get(step.sel.head.block).copied().flatten().is_some()
            && map.get(step.sel.anchor.block).copied().flatten().is_some();
        step.sel = Selection {
            anchor: place(step.sel.anchor),
            head: place(step.sel.head),
            hold: if kept { step.sel.hold } else { Hold::Text },
        };
    }
}

impl Editor {
    /// Puts into the text what others changed from `base`, the Markdown this editor last had in
    /// common with them, to `theirs`, and keeps everything of mine. Returns whether anything
    /// changed.
    pub fn take_in(&mut self, base: &str, theirs: &str) -> bool {
        if base == theirs {
            return false;
        }
        let read = Editor::load(theirs);
        // Their container ids must not be taken for any of mine.
        let above = self.next_id;
        let old = self.blocks.clone();
        // What Markdown does not hold is no change, and stays out of the merge.
        let (lines, kept): (Vec<usize>, Vec<usize>) =
            (0..old.len()).partition(|&i| unsaid(&old, i));
        let docs = Docs {
            base: said_in(Editor::load(base).blocks),
            mine: kept.iter().map(|&i| old[i].clone()).collect(),
            theirs: said_in(
                read.blocks
                    .iter()
                    .map(|b| {
                        let mut block = (**b).clone();
                        block
                            .path
                            .iter_mut()
                            .for_each(|f| *f = with_id(*f, f.id() + above));
                        Rc::new(block)
                    })
                    .collect(),
            ),
        };
        let mut next_id = above + read.next_id;
        let mut said = docs.merged(&mut next_id);
        docs.contain(&mut said, &mut next_id);
        for o in &mut said {
            o.mine = o.mine.map(|m| kept[m]);
        }
        // Each goes back in front of what followed it, behind what they put there.
        let lines = lines
            .into_iter()
            .map(|i| {
                let mut after = said
                    .iter()
                    .position(|o| o.mine.is_some_and(|m| m > i))
                    .unwrap_or(said.len());
                // Never between the rows of a table that is not its own.
                while old[i].table().is_none()
                    && after > 0
                    && said
                        .get(after)
                        .is_some_and(|o| o.unit == said[after - 1].unit)
                {
                    after -= 1;
                }
                let line = Out {
                    block: (*old[i]).clone(),
                    base: None,
                    mine: Some(i),
                    theirs: None,
                    unit: 0,
                };
                (after, line)
            })
            .collect();
        let (blocks, from) = filled(put_back(said, lines));
        let mut now = vec![None; old.len()];
        let new: Vec<Rc<Block>> = blocks
            .into_iter()
            .zip(from)
            .enumerate()
            .map(|(j, (block, m))| {
                let Some(m) = m else {
                    return Rc::new(block);
                };
                now[m].get_or_insert(j);
                if *old[m] == block {
                    old[m].clone()
                } else {
                    Rc::new(block)
                }
            })
            .collect();
        if new == old {
            return false;
        }
        // Closes the open step, so that typing after this starts its own.
        self.flush_undo();
        self.next_id = next_id;
        self.move_history(&old, &new, &now);
        self.move_selection(&old, &new, &now);
        self.blocks = new;
        self.seen = self.blocks.clone();
        self.revert = None;
        if self.sel.hold == Hold::Text && !self.all_selected {
            self.sel.anchor = self.clamp(self.sel.anchor);
            self.sel.head = self.clamp(self.sel.head);
        }
        true
    }

    fn move_history(&mut self, old: &[Rc<Block>], new: &[Rc<Block>], now: &[Option<usize>]) {
        let map: Vec<Option<usize>> = now
            .iter()
            .enumerate()
            .map(|(i, &j)| j.filter(|&j| old[i] == new[j]))
            .collect();
        // Containers a step must not bring back as they were: those that say something else
        // now, and tables with any change.
        let mut changed = HashSet::new();
        let mut frames = HashMap::new();
        for frame in new.iter().flat_map(|b| &b.path) {
            frames.insert(frame.id(), *frame);
        }
        for frame in old.iter().flat_map(|b| &b.path) {
            if frames.get(&frame.id()).is_some_and(|f| f != frame) {
                changed.insert(frame.id());
            }
        }
        let kept: HashSet<usize> = map.iter().flatten().copied().collect();
        let lost = old.iter().zip(&map).filter(|(_, j)| j.is_none());
        let added = new.iter().enumerate().filter(|(j, _)| !kept.contains(j));
        for block in lost.map(|(b, _)| b).chain(added.map(|(_, b)| b)) {
            changed.extend(block.table());
        }
        rebase(
            &mut self.undo,
            old.to_vec(),
            new.to_vec(),
            map.clone(),
            &changed,
        );
        rebase(&mut self.redo, old.to_vec(), new.to_vec(), map, &changed);
    }

    fn move_selection(&mut self, old: &[Rc<Block>], new: &[Rc<Block>], now: &[Option<usize>]) {
        let sel = self.sel;
        let place = |p: Pos| match now[p.block] {
            Some(j) => Pos::new(j, moved(p.offset, &old[p.block], &new[j])),
            None => nearest(p, now, new),
        };
        let (anchor, head) = (now[sel.anchor.block], now[sel.head.block]);
        if head.is_none() {
            self.pending = None;
        }
        let same_shape = |j: usize, i: usize| {
            new[j].kind == old[i].kind && new[j].path.len() == old[i].path.len()
        };
        let holds = match sel.hold {
            Hold::Text => anchor.is_some() && head.is_some(),
            Hold::Node(_) | Hold::Gap { .. } => head.is_some_and(|j| same_shape(j, sel.head.block)),
            Hold::Cells => anchor
                .zip(head)
                .is_some_and(|(a, h)| new[a].table().is_some() && new[a].table() == new[h].table()),
        };
        self.sel = if holds {
            Selection {
                anchor: place(sel.anchor),
                head: place(sel.head),
                hold: sel.hold,
            }
        } else {
            Selection::caret(place(sel.head))
        };
        if self.all_selected {
            let text = |i: &usize| new[*i].kind != Kind::Rule;
            let first = (0..new.len()).find(text).unwrap_or(0);
            let last = (0..new.len()).rfind(text).unwrap_or(0);
            self.sel = Selection {
                anchor: Pos::new(first, 0),
                head: Pos::new(last, new[last].len()),
                hold: Hold::Text,
            };
        }
    }
}
