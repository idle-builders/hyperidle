//! One three-way merge of two edits of a Markdown text, by lines. The editor and the runner,
//! for an agent's file, must decide the same.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;

/// Past this many differences the stretch between the first and last one counts as replaced.
const FAR: usize = 1000;
/// Past this many pairs nothing in a replaced stretch is paired.
const PAIRS: usize = 250_000;

/// A change one side made is taken, changes of different lines both stay, and one both made
/// counts once. A line both changed is mine; one that was deleted by one and changed by the
/// other stays, changed. What both put in at one place stays, theirs first.
pub fn lines(base: &str, mine: &str, theirs: &str) -> String {
    if mine == base || mine == theirs {
        return theirs.to_owned();
    }
    if theirs == base {
        return mine.to_owned();
    }
    let [mut base, mine, theirs] = [base, mine, theirs].map(|s| s.split('\n').collect::<Vec<_>>());
    if base == [""] && mine != [""] && theirs != [""] {
        base.clear();
    }
    let mut texts: [Vec<Cow<str>>; 3] =
        [base, mine, theirs].map(|lines| lines.into_iter().map(Cow::from).collect());
    // Found first: a column put in leaves a gap in the others' row of dashes.
    let places = texts.each_mut().map(|t| places(t));
    let known = same_columns(&mut texts, &places);
    let [base, mine, theirs] = texts
        .each_ref()
        .map(|t: &Vec<Cow<str>>| t.iter().map(|l| &**l).collect::<Vec<_>>());
    let [was, ours, others] =
        [(&base, 0), (&mine, 1), (&theirs, 2)].map(|(t, k)| keys(t, &places[k]));
    let (m, t) = (
        changes([&base, &mine], [&was, &ours], &known[0]),
        changes([&base, &theirs], [&was, &others], &known[1]),
    );
    let moved = moved_into_lost([&base, &theirs], [&was, &ours, &others], [&m, &t]);
    let mut out: Vec<Cow<str>> = Vec::new();
    // The line before was kept though its side deleted it.
    let mut saved = false;
    for i in 0..=base.len() {
        // A line kept though its side deleted it keeps what parted it from the one before.
        let parted = i > 0 && base[i - 1].trim().is_empty();
        let keep = |out: &mut Vec<Cow<'_, str>>, kept: &str| {
            if parted && out.last().is_some_and(|l| !l.trim().is_empty()) {
                out.push("".into());
            }
            out.push(kept.to_owned().into());
        };
        // A line one side deleted stays if the other changed it, or if it is a blank line beside
        // lines that side put in, which would run together without it.
        let stay = |out: &mut Vec<Cow<'_, str>>, kept: &str, changed: bool, side: &Changes| {
            let blank = kept.trim().is_empty();
            let parts = || !side.put[i].is_empty() || !side.put[i + 1].is_empty();
            let stays = changed || blank && (saved || parts());
            if stays {
                keep(out, kept);
            }
            stays && !blank
        };
        let (my, their) = (&m.put[i], &t.put[i]);
        // What both put in alike, at the start or the end, counts once, but not the blank lines
        // that part the rest of theirs from the rest of mine.
        let alike = |&(&a, &b): &(&usize, &usize)| ours[a] == others[b];
        let blank = |&&j: &&usize| mine[j].trim().is_empty();
        let mut start = my.iter().zip(their).take_while(alike).count();
        let (a, b) = (&my[start..], &their[start..]);
        let mut end = a.iter().rev().zip(b.iter().rev()).take_while(alike).count();
        if end < a.len().min(b.len()) {
            end -= a[a.len() - end..].iter().take_while(blank).count();
            start -= my[..start].iter().rev().take_while(blank).count();
        }
        out.extend(their[..their.len() - end].iter().map(|&j| theirs[j].into()));
        // Two writers' first words are two paragraphs.
        if base.is_empty()
            && start == 0
            && end == 0
            && their.last().is_some_and(|&j| !theirs[j].trim().is_empty())
            && my.first().is_some_and(|&j| !mine[j].trim().is_empty())
        {
            out.push("".into());
        }
        out.extend(my[start..].iter().map(|&j| mine[j].into()));
        let Some(&line) = base.get(i) else {
            break;
        };
        saved = match (m.to[i], t.to[i]) {
            (Some(a), Some(b)) => {
                let (mine, theirs) = (mine[a], theirs[b]);
                out.push(if mine == line {
                    theirs.into()
                } else if others[b] == was[i] {
                    mine.into()
                } else if ours[a] == was[i] {
                    theirs.into()
                } else {
                    // A line of code is one line, whatever stands in it.
                    let row = match places[0][i] {
                        Place::Code(_) => None,
                        place => cells(line, mine, theirs, place == Place::Dashes),
                    };
                    row.map_or(mine.into(), Cow::from)
                });
                false
            }
            (Some(a), None) => stay(&mut out, mine[a], ours[a] != was[i] || moved[i], &m),
            (None, Some(b)) => stay(&mut out, theirs[b], others[b] != was[i], &t),
            (None, None) => false,
        };
    }
    out.join("\n")
}

/// Which lines they deleted by joining them to one that loses to mine: the words stand nowhere
/// else, so these stay, with all they deleted around them.
fn moved_into_lost(
    [base, theirs]: [&[&str]; 2],
    [was, ours, others]: [&[Key]; 3],
    [m, t]: [&Changes; 2],
) -> Vec<bool> {
    let mut out = vec![false; base.len()];
    let mut from = 0;
    // Their changes in stretches, each up to a line they left alone.
    while from < base.len() {
        let same = |i: usize| t.to[i].is_some_and(|b| others[b] == was[i]);
        let to = (from..base.len()).find(|&i| same(i)).unwrap_or(base.len());
        // A table row is never joined to another.
        let gone: Vec<&str> = (from..to)
            .filter(|&i| t.to[i].is_none() && split(base[i].trim_end()).is_none())
            .map(|i| words(base[i]))
            .filter(|w| !w.is_empty())
            .collect();
        let took = (from..to).any(|i| {
            m.to[i].zip(t.to[i]).is_some_and(|(a, b)| {
                ours[a] != was[i]
                    && ours[a] != others[b]
                    && gone.iter().any(|w| theirs[b].contains(w))
            })
        });
        out[from..to].fill(took);
        from = to + 1;
    }
    out
}

/// What a line says: two lines that say the same count as one.
#[derive(PartialEq)]
struct Key<'a> {
    /// In how many quotes a numbered item stands.
    item: Option<usize>,
    /// The row of dashes under a table's header.
    dashes: bool,
    says: Cow<'a, str>,
}

/// What a line is, as far as it decides what the line says.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Text,
    /// The first row of a table.
    Header,
    Dashes,
    /// In a code block so far in.
    Code(usize),
}

fn keys<'a>(text: &[&'a str], places: &[Place]) -> Vec<Key<'a>> {
    text.iter().zip(places).map(|(l, &p)| key(l, p)).collect()
}

/// A table row says its cells, whatever the spaces in them, and the row of dashes however many
/// there are. A line of a list says its words without the number of an ordered item, as one new
/// item renumbers all after it, and without the spaces around it: a tenth item moves all others
/// in by one. A line of code says all that stands in it, from where its block starts.
fn key(line: &str, place: Place) -> Key<'_> {
    let dashes = place == Place::Dashes;
    let says = |item, says| Key { item, dashes, says };
    if let Place::Code(column) = place {
        let before = line.len() - line.trim_start_matches([' ', '>']).len();
        return says(None, line[before.min(column)..].into());
    }
    let line = line.trim();
    let item = line.trim_start_matches([' ', '>']);
    if item.starts_with('|')
        && let Some(parts) = split(line)
    {
        let cells: Vec<Cow<str>> = parts.iter().map(|c| said(c, dashes)).collect();
        return says(None, cells.join("|").into());
    }
    let rest = item.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() < item.len() && (rest.starts_with(". ") || rest.starts_with(") ")) {
        let quotes = line[..line.len() - item.len()].matches('>').count();
        says(Some(quotes), rest.into())
    } else {
        says(None, line.into())
    }
}

/// What a table cell says; of one of dashes only where its colons are.
fn said(cell: &str, dashes: bool) -> Cow<'_, str> {
    let cell = cell.trim();
    if !dashes || !dashed(cell) {
        return cell.into();
    }
    let colon = |at: bool| if at { ":" } else { "" };
    let (left, right) = (cell.starts_with(':'), cell.ends_with(':'));
    format!("{}-{}", colon(left), colon(right)).into()
}

/// A cell of the row under a table's header.
fn dashed(cell: &str) -> bool {
    let cell = cell.trim();
    let cell = cell.strip_prefix(':').unwrap_or(cell);
    let cell = cell.strip_suffix(':').unwrap_or(cell);
    !cell.is_empty() && cell.bytes().all(|c| c == b'-')
}

/// A table row's parts between the `|`s: what stands before it, its cells, and nothing.
fn split(row: &str) -> Option<Vec<String>> {
    // Asked of every pair of lines that may be one: most are no rows.
    if !row.ends_with('|') {
        return None;
    }
    let mut out = vec![String::new()];
    let mut escaped = false;
    for c in row.chars() {
        if c == '|' && !escaped {
            out.push(String::new());
        } else {
            out.last_mut().expect("a cell").push(c);
        }
        escaped = c == '\\';
    }
    (out.len() > 2).then_some(out)
}

/// A table of a text: its first line and its rows' parts. The second row is the one of dashes.
type Table = (usize, Vec<Vec<String>>);

/// What opened a code block: its mark and how many, in how many quotes and how far in.
#[derive(Clone, Copy)]
struct Fence {
    mark: char,
    long: usize,
    quotes: usize,
    column: usize,
}

/// What stands behind the marks of quotes and list items.
fn inside(line: &str) -> &str {
    let mut at = line.trim_start_matches([' ', '>']);
    loop {
        let item = at.trim_start_matches(|c: char| c.is_ascii_digit());
        let marks: &[char] = match at.len() - item.len() {
            0 => &['-', '*', '+'],
            1..=9 => &['.', ')'],
            _ => return at,
        };
        match item
            .strip_prefix(marks)
            .filter(|rest| rest.starts_with(' '))
        {
            Some(rest) => at = rest.trim_start_matches([' ', '>']),
            None => return at,
        }
    }
}

/// The code block the text is in after `line`. Only as many of the same marks, alone on their
/// line and in the same place, close it.
fn fence(open: Option<Fence>, line: &str) -> Option<Fence> {
    let at = match open {
        None => inside(line),
        Some(_) => line.trim_start_matches([' ', '>']),
    };
    let Some(mark) = at.chars().next().filter(|c| ['`', '~'].contains(c)) else {
        return open;
    };
    let rest = at.trim_start_matches(mark);
    let column = line.len() - at.len();
    let this = Fence {
        mark,
        long: at.len() - rest.len(),
        quotes: line[..column].matches('>').count(),
        column,
    };
    match open {
        None if this.long >= 3 && !(mark == '`' && rest.contains('`')) => Some(this),
        Some(by)
            if by.mark == mark
                && this.long >= by.long
                && this.quotes == by.quotes
                && column <= by.column + 3
                && rest.trim_matches([' ', '\t', '\r']).is_empty() =>
        {
            None
        }
        _ => open,
    }
}

/// A line as a table row with a `|` at both ends, as the editor writes it; it may come without.
/// `words` is what stands behind the marks before it.
fn framed(line: &str, words: &str) -> Option<String> {
    let before = line.len() - words.len();
    let (line, words) = (line.trim_end(), words.trim_end());
    if split(line)
        .is_some_and(|parts| parts[0].len() == before && parts[parts.len() - 1].is_empty())
    {
        return Some(line.to_owned());
    }
    // So far in it may be code.
    let far = line.starts_with("    ");
    if far || !words.contains('|') || words.starts_with(['#', '<']) {
        return None;
    }
    let first = if words.starts_with('|') { "" } else { "|" };
    let mut row = format!("{}{first}{words}", &line[..before]);
    if !row.ends_with('|') || row.ends_with("\\|") {
        row.push('|');
    }
    split(&row).map(|_| row)
}

/// What each line is. A row with as many cells of dashes under it is a table's header; further
/// down in a table such a row is one as any other, and what is in a code block is no table. Gives
/// every row of a table a `|` at both ends and as many cells as the header, so that it merges by
/// cells.
fn places(text: &mut [Cow<str>]) -> Vec<Place> {
    /// A table's rows: how many parts, in how many quotes, how far in, and behind a list mark.
    struct Rows {
        width: usize,
        quotes: usize,
        column: usize,
        item: bool,
        /// Whether it surely is a table to the editor too, and no paragraph that goes on.
        sure: bool,
    }
    let quotes = |before: &str| before.matches('>').count();
    // A further row, if the line is one: behind no list mark, and as far in as the header. One
    // the editor wrote may stand a little aside.
    let row = |line: &str, table: &Rows| {
        let words = line.trim_start_matches([' ', '>']);
        let column = line.len() - words.len();
        let row = framed(line, words)?;
        let near = match table.item {
            true => (table.column..table.column + 4).contains(&column),
            false => !line.starts_with("    "),
        };
        let written = row == line.trim_end();
        let fits = column == table.column || near && written;
        (fits && inside(line).len() == words.len() && quotes(&line[..column]) == table.quotes)
            .then_some(row)
    };
    let mut out = vec![Place::Text; text.len()];
    let (mut code, mut table) = (None, None::<Rows>);
    for at in 0..text.len() {
        code = fence(code, &text[at]);
        if let Some(Fence { column, .. }) = code {
            out[at] = Place::Code(column);
            table = None;
            continue;
        }
        if out[at] == Place::Text && table.is_none() {
            let line = &text[at];
            let under = |this: &Rows| {
                let under = text.get(at + 1).and_then(|next| row(next, this));
                under.and_then(|under| split(&under)).is_some_and(|under| {
                    under.len() == this.width && under[1..under.len() - 1].iter().all(|c| dashed(c))
                })
            };
            let level = |column: usize| {
                let next = text
                    .get(at + 1)
                    .map(|l| l.len() - l.trim_start_matches([' ', '>']).len());
                next == Some(column)
            };
            // A table's first cell may start like a list; else it may stand in the list's item.
            let found = [line.trim_start_matches([' ', '>']), inside(line)]
                .into_iter()
                .enumerate()
                .find_map(|(k, words)| {
                    let before = &line[..line.len() - words.len()];
                    let header = framed(line, words)?;
                    let written = header == line.trim_end();
                    let this = Rows {
                        width: split(&header)?.len(),
                        quotes: quotes(before),
                        column: before.len(),
                        item: k > 0,
                        sure: (at == 0 || blank(&text[at - 1]))
                            && (written || words == inside(line) && level(before.len())),
                    };
                    ((k == 0 || written) && under(&this)).then_some((header, written, this))
                });
            let Some((header, written, this)) = found else {
                continue;
            };
            out[at + 1] = Place::Dashes;
            if written || this.sure {
                out[at] = Place::Header;
            }
            if !written && this.sure {
                text[at] = header.into();
            }
            table = Some(this);
            continue;
        }
        let whole = table.as_ref().and_then(|t| Some((t, row(&text[at], t)?)));
        let Some((of, mut row)) = whole else {
            table = None;
            continue;
        };
        let count = split(&row).map_or(0, |parts| parts.len());
        row.extend((count..of.width).map(|_| "  |"));
        if of.sure && row != text[at].trim_end() {
            text[at] = row.into();
        }
    }
    out
}

fn tables(text: &[Cow<str>], places: &[Place]) -> Vec<Table> {
    let parts = |line: &Cow<str>| split(line.trim_end());
    let mut out = Vec::new();
    for from in (0..text.len()).filter(|&at| places[at] == Place::Header) {
        let rows: Vec<_> = text[from..].iter().map_while(parts).collect();
        // A line with a `|` right after them may be a row we cannot read.
        let whole = text.get(from + rows.len()).is_none_or(|l| !l.contains('|'));
        if whole && rows.iter().all(|r| r.len() == rows[0].len()) {
            out.push((from, rows));
        }
    }
    out
}

/// The words of each row's cells, trimmed once, as pairs of rows are compared by them.
fn worded(rows: &[Vec<String>]) -> Vec<Vec<&str>> {
    let mut out: Vec<Vec<&str>> = rows
        .iter()
        .map(|r| r[1..r.len() - 1].iter().map(|c| c.trim()).collect())
        .collect();
    out.iter_mut().for_each(|r| r.retain(|c| !c.is_empty()));
    // The row of dashes says nothing.
    out[1].clear();
    out
}

/// Which column of `side` is which of `base`, judged by the rows that correspond; `None` for a
/// new one.
fn columns(base: &[Vec<String>], side: &[Vec<String>]) -> Vec<Option<usize>> {
    let (width, wide) = (base[0].len() - 2, side[0].len() - 2);
    // A side as wide as the base changed no column, whatever moved between its cells.
    if width == wide {
        return (0..width).map(Some).collect();
    }
    // The first rows are enough to tell the columns by.
    let [base, side] = [base, side].map(|rows| &rows[..rows.len().min(PAIRS.isqrt())]);
    let b = worded(side);
    // As many rows on both sides are paired in order; else, after the header and the dashes, by
    // the first cell before the others.
    let rows = if base.len() == side.len() {
        (0..base.len()).map(|i| (i, i)).collect()
    } else {
        let [once, there] = [base, side].map(|rows| once(rows[2..].iter().map(|r| r[1].trim())));
        pairs_by(base.len(), side.len(), |i, j| match (i, j) {
            (0, 0) | (1, 1) => usize::MAX / 4,
            _ => {
                let (first, other) = (base[i][1].trim(), side[j][1].trim());
                let alone = once.contains(first) && there.contains(other);
                let equal = (1..width).filter(|&x| {
                    let cell = base[i][x + 1].trim();
                    !cell.is_empty() && b[j].contains(&cell)
                });
                alike_rows(first, other, alone, equal)
            }
        })
    };
    // A name that stands once in both headers says which column it is, before any cell does.
    // Between such ones, sure columns are those with the same or nearly the same words in the
    // same rows, the header counting as two of them.
    let [was, is] = [base, side].map(|rows| {
        let names = rows[0][1..rows[0].len() - 1].iter();
        names.map(|n| n.trim()).collect::<Vec<_>>()
    });
    let [once_was, once_is] = [&was, &is].map(|names| once(names.iter().copied()));
    let named = |name: &str| once_was.contains(name) && once_is.contains(name);
    let matched = pairs_by(width, wide, |x, y| {
        if named(was[x]) || named(is[y]) {
            return usize::from(was[x] == is[y]) << 32;
        }
        let like = |&(i, j): &(usize, usize)| {
            let (was, is) = (base[i][x + 1].trim(), side[j][y + 1].trim());
            let (start, end) = ends(was, is);
            let like = match () {
                _ if i == 1 || was.is_empty() => 0,
                _ if was == is => 10,
                _ if (start + end) * 2 >= was.len().max(is.len()) => 1,
                _ => 0,
            };
            if i == 0 { like * 2 } else { like }
        };
        // Of two as sure, the one that moves less.
        let like: usize = rows.iter().map(like).sum();
        like * 2 + usize::from(like > 0 && x == y)
    });
    let mut out = vec![None; wide];
    let (mut x, mut y) = (0, 0);
    for (m, n) in matched.into_iter().chain([(width, wide)]) {
        // Between two sure ones they were written over, in order; the rest are new or gone.
        (y..n).zip(x..m).for_each(|(y, x)| out[y] = Some(x));
        if n < wide {
            out[n] = Some(m);
        }
        (x, y) = (m + 1, n + 1);
    }
    out
}

/// Which row of `side` each row of `base` became, compared by the columns both have.
fn partners_of_rows(
    base: &[Vec<String>],
    side: &[Vec<String>],
    columns: &[Option<usize>],
) -> Vec<Option<usize>> {
    let both: Vec<(usize, usize)> = columns
        .iter()
        .enumerate()
        .filter_map(|(y, x)| Some(((*x)?, y)))
        .collect();
    let only = |table: &[Vec<String>], at: fn(&(usize, usize)) -> usize| -> Vec<String> {
        let cells = |row: &Vec<String>| {
            let cells = both.iter().map(|c| row[at(c) + 1].as_str());
            format!("|{}|", cells.collect::<Vec<_>>().join("|"))
        };
        table[2..].iter().map(cells).collect()
    };
    let (a, b) = (only(base, |c| c.0), only(side, |c| c.1));
    let [a, b] = [&a, &b].map(|t| t.iter().map(String::as_str).collect::<Vec<_>>());
    let keys = [&a, &b].map(|t| t.iter().map(|l| key(l, Place::Text)).collect::<Vec<_>>());
    let body = changes([&a, &b], [&keys[0], &keys[1]], &[])
        .to
        .into_iter()
        .map(|j| j.map(|j| j + 2));
    [Some(0), Some(1)].into_iter().chain(body).collect()
}

/// Gives all three forms of a table the same columns where a side put one in or took one out,
/// so that the rows merge cell by cell. Says for each side which rows of such a table are
/// which, as a column that went may be what told them apart.
fn same_columns(texts: &mut [Vec<Cow<str>>; 3], places: &[Vec<Place>; 3]) -> [Vec<Known>; 2] {
    let mut known = [Vec::new(), Vec::new()];
    let found = [0, 1, 2].map(|k| tables(&texts[k], &places[k]));
    let [were, mine, theirs] = found
        .each_ref()
        .map(|f| f.iter().map(|t| t.1[0].len()).collect::<Vec<_>>());
    // Tables as wide as they were merge row by row.
    if were == mine && were == theirs {
        return known;
    }
    let all = found.each_ref().map(|f| {
        let words = |t: &Table| {
            worded(&t.1)
                .concat()
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        f.iter().map(words).collect::<Vec<HashSet<String>>>()
    });
    // By the words they share; one with none left is the one at the same place.
    let partners = |k: usize| {
        pairs_by(all[0].len(), all[k].len(), |i, j| {
            all[0][i].intersection(&all[k][j]).count() * 2 + usize::from(i == j)
        })
    };
    let (mine, theirs) = (partners(1), partners(2));
    for (b, m) in mine {
        let Some(&(_, t)) = theirs.iter().find(|p| p.0 == b) else {
            continue;
        };
        let forms = [&found[0][b], &found[1][m], &found[2][t]];
        let [base, mine, theirs] = forms.map(|f| &f.1);
        if mine[0].len() == base[0].len() && theirs[0].len() == base[0].len() {
            continue;
        }
        let (m, t) = (columns(base, mine), columns(base, theirs));
        let width = base[0].len() - 2;
        // The new columns of a side that stand before column `gap` of the base.
        let new = |side: &[Option<usize>], gap: usize| -> Vec<usize> {
            let after = |y: &usize| {
                side[..*y]
                    .iter()
                    .rev()
                    .find_map(|&x| x)
                    .map_or(0, |x| x + 1)
            };
            (0..side.len())
                .filter(|y| side[*y].is_none() && after(y) == gap)
                .collect()
        };
        // For each column of the result, where it stands in each form.
        let mut layout: Vec<[Option<usize>; 3]> = Vec::new();
        for gap in 0..=width {
            let from = layout.len();
            layout.extend(new(&t, gap).into_iter().map(|y| [None, None, Some(y)]));
            for y in new(&m, gap) {
                // The same column from both counts once.
                let same = |c: &&mut [Option<usize>; 3]| {
                    c[1].is_none()
                        && c[2].is_some_and(|z| {
                            let column = |rows: &[Vec<String>], z: usize| {
                                rows.iter()
                                    .map(|r| r[z + 1].trim().to_owned())
                                    .collect::<Vec<_>>()
                            };
                            column(mine, y) == column(theirs, z)
                        })
                };
                match layout[from..].iter_mut().find(same) {
                    Some(column) => column[1] = Some(y),
                    None => layout.push([None, Some(y), None]),
                }
            }
            let kept = [&m, &t].map(|side| side.iter().position(|&x| x == Some(gap)));
            if let [Some(m), Some(t)] = kept {
                layout.push([Some(gap), Some(m), Some(t)]);
            }
        }
        if layout.is_empty() {
            continue;
        }
        // For each form, where each row of the base stands in it.
        let to = [
            (0..base.len()).map(Some).collect(),
            partners_of_rows(base, mine, &m),
            partners_of_rows(base, theirs, &t),
        ];
        // Whether a side's form of row `b` still has one of its words where it was.
        let holds = |b: usize, side: usize| {
            let columns = [&m, &t][side - 1].iter().enumerate();
            to[side][b].is_some_and(|j| {
                columns.filter_map(|(y, x)| Some((y, (*x)?))).any(|(y, x)| {
                    let was = base[b][x + 1].trim();
                    !was.is_empty() && was == forms[side].1[j][y + 1].trim()
                })
            })
        };
        for side in 1..3 {
            let (was, is) = (forms[0].0, forms[side].0);
            let pairs = to[side].iter().enumerate();
            known[side - 1].push(Known {
                was: was..was + base.len(),
                is: is..is + forms[side].1.len(),
                pairs: pairs
                    .filter_map(|(b, j)| Some((was + b, is + (*j)?)))
                    .collect(),
            });
        }
        for (k, (from, form)) in forms.into_iter().enumerate() {
            let mut of = vec![None; form.len()];
            for (b, j) in to[k].iter().enumerate() {
                if let Some(j) = *j {
                    of[j] = Some(b);
                }
            }
            for (i, (row, of)) in form.iter().zip(of).enumerate() {
                let cells = layout.iter().map(|c| match c[k] {
                    Some(y) => &row[y + 1],
                    // A column a side put in: that side's own cell of this row, so that it
                    // changes nothing here. Not in the base for a row the other side may have
                    // taken out: what was written there keeps the row.
                    None => {
                        let (adder, y) = c[2].map_or_else(|| (1, c[1].unwrap_or(0)), |y| (2, y));
                        of.filter(|&b| k > 0 || (1..3).all(|s| s == adder || holds(b, s)))
                            .and_then(|b| to[adder][b])
                            .map_or("  ", |j| &forms[adder].1[j][y + 1])
                    }
                });
                let parts: Vec<&str> = [&*row[0]].into_iter().chain(cells).chain([""]).collect();
                texts[k][from + i] = parts.join("|").into();
            }
        }
    }
    known
}

/// Two forms of one table row, cell by cell.
fn cells(base: &str, mine: &str, theirs: &str, dashes: bool) -> Option<String> {
    let [base, mine, theirs] = [base, mine, theirs].map(|row| split(row.trim_end()));
    let (base, mine, theirs) = (base?, mine?, theirs?);
    if mine.len() != base.len() || theirs.len() != base.len() {
        return None;
    }
    let cell = |((b, m), t): ((&String, String), String)| {
        if said(&m, dashes) == said(b, dashes) {
            t
        } else {
            m
        }
    };
    let row: Vec<String> = base.iter().zip(mine).zip(theirs).map(cell).collect();
    Some(row.join("|"))
}

/// A table of the base and of a side, and which of their lines are one.
struct Known {
    was: Range<usize>,
    is: Range<usize>,
    pairs: Vec<(usize, usize)>,
}

struct Changes {
    /// What each line of the base became.
    to: Vec<Option<usize>>,
    /// What is new before each line of the base, and at its end.
    put: Vec<Vec<usize>>,
}

fn changes([base, side]: [&[&str]; 2], keys: [&[Key]; 2], known: &[Known]) -> Changes {
    let mut out = Changes {
        to: vec![None; base.len()],
        put: vec![Vec::new(); base.len() + 1],
    };
    let (mut i, mut j) = (0, 0);
    let equal = same(keys[0], keys[1]);
    let lone = keys.map(alone);
    // A blank line with nothing equal right beside it says nothing about what became of what:
    // paired by itself it would part a line from its changed form.
    let words = |i: usize| !blank(base[i]);
    let firm = |n: usize| {
        let (a, b) = equal[n];
        let beside = [n.wrapping_sub(1), n + 1];
        words(a)
            || beside.iter().filter_map(|&m| equal.get(m)).any(|&(x, y)| {
                words(x)
                    && (x, y)
                        == if x < a {
                            (a - 1, b.wrapping_sub(1))
                        } else {
                            (a + 1, b + 1)
                        }
            })
    };
    // Equal lines pair the rest, on the same side of each known table in both texts.
    let clear = |(a, b): (usize, usize)| {
        known
            .iter()
            .all(|k| a < k.was.start && b < k.is.start || a >= k.was.end && b >= k.is.end)
    };
    let mut anchors: Vec<(usize, usize)> = (0..equal.len())
        .filter(|&n| firm(n) && clear(equal[n]))
        .map(|n| equal[n])
        .chain(known.iter().flat_map(|k| k.pairs.iter().copied()))
        .collect();
    anchors.sort_unstable();
    for (a, b) in anchors.into_iter().chain([(base.len(), side.len())]) {
        let mut next = (i, j);
        let alike = pairs_by(a - i, b - j, |x, y| {
            let (left, right) = (&keys[0][i + x], &keys[1][j + y]);
            let alone = lone[0][i + x] && lone[1][j + y];
            if left.dashes != right.dashes {
                return 0;
            }
            likeness(&left.says, &right.says, left.item == right.item, alone)
        });
        // Rows with a first cell that names them on both sides are one; between two of them as
        // many rows on both sides are again in order, before any is likened to another.
        let name = |line: &str| split(line.trim_end()).map(|row| row[1].trim().to_owned());
        let named = |m: usize, n: usize| lone[0][m] && lone[1][n] && name(base[m]) == name(side[n]);
        let (mut matches, mut held) = (Vec::new(), Vec::new());
        let (mut from, mut x, mut y) = ((i, j), i, j);
        let ends = alike.into_iter().map(|(m, n)| (i + m, j + n));
        for (m, n) in ends.chain([(a, b)]) {
            held.extend(left_over(base, side, x..m, y..n));
            if m < a && !named(m, n) {
                held.push((m, n));
            } else {
                let rows = in_order(base, side, from.0..m, from.1..n);
                match rows.filter(|r| !r.is_empty()) {
                    Some(rows) => {
                        held.clear();
                        matches.extend(rows);
                    }
                    None => matches.append(&mut held),
                }
                if m < a {
                    matches.push((m, n));
                }
                from = (m + 1, n + 1);
            }
            (x, y) = (m + 1, n + 1);
        }
        // A row of a known table without a partner there has none.
        let taken = |&(x, y): &(usize, usize)| {
            known
                .iter()
                .any(|k| k.was.contains(&x) || k.is.contains(&y))
        };
        for (x, y) in matches.into_iter().filter(|m| !taken(m)) {
            // New lines stand as early as they can, so that both sides agree on where.
            out.put[next.0].extend(next.1..y);
            out.to[x] = Some(y);
            next = (x + 1, y + 1);
        }
        out.put[next.0].extend(next.1..b);
        if a < base.len() {
            out.to[a] = Some(b);
        }
        (i, j) = (a + 1, b + 1);
    }
    out
}

/// A blank line, also one of a quote.
fn blank(line: &str) -> bool {
    line.trim_start_matches([' ', '>']).is_empty()
}

/// Table rows on both sides and as many: nobody put one in or took one out, cells were changed.
fn in_order(
    base: &[&str],
    side: &[&str],
    was: Range<usize>,
    is: Range<usize>,
) -> Option<Vec<(usize, usize)>> {
    let worded = |text: &[&str], at: Range<usize>| -> Vec<usize> {
        at.filter(|&k| !blank(text[k])).collect()
    };
    let (a, b) = (worded(base, was), worded(side, is));
    let rows =
        |text: &[&str], at: &[usize]| at.iter().all(|&k| split(text[k].trim_end()).is_some());
    (a.len() == b.len() && rows(base, &a) && rows(side, &b)).then(|| a.into_iter().zip(b).collect())
}

/// What is left between two pairs, though unlike: one line with words on both sides is one line
/// changed.
fn left_over(
    base: &[&str],
    side: &[&str],
    was: Range<usize>,
    is: Range<usize>,
) -> Option<(usize, usize)> {
    let one = |text: &[&str], at: Range<usize>| {
        let mut worded = at.filter(|&k| !blank(text[k]));
        worded.next().filter(|_| worded.next().is_none())
    };
    one(base, was).zip(one(side, is))
}

/// How much two texts have the same at their start and at their end, in bytes of whole letters.
pub fn ends(a: &str, b: &str) -> (usize, usize) {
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

/// A line without the markers around its words.
fn words(line: &str) -> &str {
    // A tick box's `x` is a marker too.
    let line = line.trim_start_matches([' ', '>', '-']);
    let line = line.strip_prefix("[x] ").unwrap_or(line);
    line.trim_matches(|c: char| !c.is_alphanumeric())
}

/// How likely `b` is a changed form of `a`, 0 for not at all.
fn likeness(a: &str, b: &str, same_item: bool, alone: bool) -> usize {
    // Blank lines only decide between what is as likely without them.
    const WORDS: usize = PAIRS.isqrt() + 1;
    if a.ends_with('|') && b.ends_with('|') {
        let (mut a, mut b) = (a.split('|').skip(1), b.split('|').skip(1));
        let (x, y) = (a.next().unwrap_or(""), b.next().unwrap_or(""));
        let cells = a.zip(b).enumerate();
        let equal = cells.filter(|(_, (a, b))| a == b && !a.is_empty());
        return alike_rows(x, y, alone, equal.map(|(at, _)| at + 1)) * WORDS;
    }
    if same_item && a == b {
        return (a.len() * 3 * WORDS).max(1);
    }
    let marked = usize::from(same_item && a.chars().next() == b.chars().next());
    let [a, b] = [a, b].map(words);
    let (start, end) = ends(a, b);
    // The same start counts double: a joined or split line goes on as its first part.
    let shared = start * 2 + end;
    let close = a == b || shared > 0 && shared * 2 >= a.len().min(b.len());
    if close && !a.is_empty() {
        (shared + marked + 1) * WORDS
    } else {
        0
    }
}

/// The first cells of rows that stand in one place only, so that they name their row.
fn once<'a>(names: impl Iterator<Item = &'a str>) -> HashSet<&'a str> {
    let (mut seen, mut twice) = (HashSet::new(), HashSet::new());
    for name in names.filter(|n| !n.is_empty()) {
        if !seen.insert(name) {
            twice.insert(name);
        }
    }
    &seen - &twice
}

/// For each line, whether it is a table row whose first cell no other row of its table has. The
/// row of dashes names nothing.
fn alone(keys: &[Key]) -> Vec<bool> {
    let row = |k: &Key| k.says.ends_with('|');
    let first = |k: &Key| {
        let name = k.says.split('|').nth(1).filter(|_| !k.dashes);
        name.map(str::to_owned)
    };
    let mut out = Vec::new();
    for run in keys.chunk_by(|a, b| row(a) && row(b)) {
        let names: Vec<String> = run.iter().filter_map(first).collect();
        let once = once(names.iter().map(String::as_str));
        out.extend(
            run.iter()
                .map(|k| first(k).is_some_and(|n| once.contains(n.as_str()))),
        );
    }
    out
}

/// How likely two table rows are one. A first cell that names its row on both sides (`alone`)
/// says so, the same before a longer form of it, before anything else. Then each cell alike
/// counts, and a first cell only like the other for half a cell. Of rows with as many, the one
/// alike further left (`equal`: which cells after the first), then by more letters of the first.
fn alike_rows(first: &str, other: &str, alone: bool, equal: impl Iterator<Item = usize>) -> usize {
    let bit = |at: usize| 1usize << 15usize.saturating_sub(at);
    let (mut same, left) = equal.fold((0, 0), |(n, m), at| (n + 1, m | bit(at)));
    let (start, end) = ends(first, other);
    let shared = start + end;
    let longer = |a: &str, b: &str| b.strip_prefix(a).is_some_and(|rest| rest.starts_with(' '));
    let named = match () {
        _ if first.is_empty() => 0,
        _ if alone && first == other => 192,
        _ if alone && (longer(first, other) || longer(other, first)) => 128,
        // A first cell that repeats counts as a cell, though not as one further left.
        _ if first == other => {
            same += 1;
            0
        }
        _ => 0,
    };
    let half = first != other && start * 2 > first.len().min(other.len());
    let cells = named
        + if named > 0 {
            same
        } else {
            same * 2 + usize::from(half)
        };
    match cells.min(255) {
        0 => 0,
        cells => (cells << 22) | (left << 6) | shared.min(63),
    }
}

/// The longest run of equal elements in order (Myers).
pub fn same<T: PartialEq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let mut out: Vec<(usize, usize)> = (0..start).map(|i| (i, i)).collect();
    let (x, y) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    out.extend(
        between(x, y)
            .into_iter()
            .map(|(i, j)| (start + i, start + j)),
    );
    out.extend((0..end).map(|i| (a.len() - end + i, b.len() - end + i)));
    out
}

fn between<T: PartialEq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    if n == 0 || m == 0 {
        return Vec::new();
    }
    let far = FAR.min(a.len() + b.len()) as isize;
    // Per number of differences `d`, how far along `a` each diagonal `-d..=d` gets.
    let mut trace: Vec<Vec<usize>> = Vec::new();
    for d in 0..=far {
        let mut row = vec![0; 2 * d as usize + 1];
        for k in (-d..=d).step_by(2) {
            let mut x = match trace.last() {
                None => 0,
                Some(last) => {
                    let at = |k: isize| last[(k + d - 1) as usize] as isize;
                    if k == -d || k != d && at(k - 1) < at(k + 1) {
                        at(k + 1)
                    } else {
                        at(k - 1) + 1
                    }
                }
            };
            while x < n && x - k < m && x - k >= 0 && a[x as usize] == b[(x - k) as usize] {
                x += 1;
            }
            row[(k + d) as usize] = x as usize;
            if x >= n && x - k >= m {
                trace.push(row);
                return walk_back(&trace, n, m);
            }
        }
        trace.push(row);
    }
    Vec::new()
}

fn walk_back(trace: &[Vec<usize>], n: isize, m: isize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let (mut x, mut y) = (n, m);
    for d in (1..trace.len() as isize).rev() {
        let last = &trace[d as usize - 1];
        let at = |k: isize| last[(k + d - 1) as usize] as isize;
        let k = x - y;
        let down = k == -d || k != d && at(k - 1) < at(k + 1);
        let from_k = if down { k + 1 } else { k - 1 };
        let from = at(from_k);
        let start = if down { from } else { from + 1 };
        while x > start {
            x -= 1;
            y -= 1;
            out.push((x as usize, y as usize));
        }
        (x, y) = (from, from - from_k);
    }
    while x > 0 && y > 0 {
        x -= 1;
        y -= 1;
        out.push((x as usize, y as usize));
    }
    out.reverse();
    out
}

/// Which texts of a replaced stretch are the changed form of which: the choice of pairs, in
/// order, that are the most alike.
pub fn pairs(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    pairs_by(a.len(), b.len(), |i, j| likeness(a[i], b[j], true, false))
}

fn pairs_by(n: usize, m: usize, likeness: impl Fn(usize, usize) -> usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if n * m == 0 || n * m > PAIRS {
        return out;
    }
    let mut best = vec![0; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    let mut score = vec![0; n * m];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let s = likeness(i, j);
            score[i * m + j] = s;
            let skip = best[at(i + 1, j)].max(best[at(i, j + 1)]);
            let take = if s > 0 { s + best[at(i + 1, j + 1)] } else { 0 };
            best[at(i, j)] = skip.max(take);
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        let s = score[i * m + j];
        if s > 0 && best[at(i, j)] == s + best[at(i + 1, j + 1)] {
            out.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if best[at(i, j)] == best[at(i + 1, j)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// `/` parts the lines.
    fn merged(base: &str, mine: &str, theirs: &str) -> String {
        let text = |s: &str| s.replace('/', "\n");
        lines(&text(base), &text(mine), &text(theirs)).replace('\n', "/")
    }

    #[test]
    fn each_sides_changes_stay_and_mine_wins_a_clash() {
        for (base, mine, theirs, result) in [
            // One side only.
            ("a/b/c", "a/b/c", "a/B/c", "a/B/c"),
            ("a/b/c", "a/c", "a/b/c", "a/c"),
            ("a/b/c", "a/b/c", "a/b/x/c", "a/b/x/c"),
            // Lines right beside each other.
            (
                "ant/bee/cat",
                "ant1/bee/cat",
                "ant/bee1/cat",
                "ant1/bee1/cat",
            ),
            // The same change counts once, and a clash is mine.
            ("ant", "ant1", "ant1", "ant1"),
            ("ant", "ant/x", "ant/x", "ant/x"),
            ("ant", "ant1", "ant2", "ant1"),
            // Deleted by one, changed by the other.
            ("a/bee/c", "a/c", "a/bee1/c", "a/bee1/c"),
            ("a/bee/c", "a/bee1/c", "a/c", "a/bee1/c"),
            ("a/b/c", "a/c", "a/c", "a/c"),
            // The blank lines around what one side added stay, though the other deleted them.
            ("x//y", "x//new//more//y", "x", "x//new//more/"),
            // Both put lines in at one place.
            ("a/b", "a/m/b", "a/t/b", "a/t/m/b"),
            ("a", "a/x/y", "a/x/z", "a/x/z/y"),
            ("a//b", "a//x//b", "a//y//b", "a//y//x//b"),
            ("a//b", "a//x//c//b", "a//y//c//b", "a//y//x//c//b"),
            ("a", "a/b/c", "a/d/c", "a/d/b/c"),
            ("a", "a//x//y", "a//x//z", "a//x//z//y"),
            ("", "x", "y", "y//x"),
            ("", "x/", "y/", "y//x/"),
            (
                "1. cat/> 1. cat",
                "1. cat mine/> 1. cat",
                "> 1. cat theirs",
                "1. cat mine/> 1. cat theirs",
            ),
            ("a", "a//x", "a//y//x", "a//y//x"),
            ("", "題//甲", "題//乙", "題//乙//甲"),
            ("", "甲//😀", "乙//😀", "乙//甲//😀"),
            ("a", "a/> 1. cat", "a/1. cat", "a/1. cat/> 1. cat"),
            ("a", "a/. cat", "a/1. cat", "a/1. cat/. cat"),
            ("ant", "ant ", "ant more", "ant more"),
            ("a", "a//x", "a//y", "a//y//x"),
            // Their new line before the one they changed does not cost it.
            ("ant", "ant1", "new/ant2", "new/ant1"),
            ("ant", "ant1", "ant2/new", "ant1/new"),
            // They joined the next line to the one that is mine: its words stand nowhere else.
            ("ant//bee/c", "ant1//bee/c", "antbee/c", "ant1//bee/c"),
            ("- ant/- bee", "- ant1/- bee", "- antbee", "- ant1/- bee"),
            ("ant//bee/c", "ant//bee1/c", "antbee/c", "antbee//bee1/c"),
            ("ant//bee/c", "ant1//bee/c", "ant2/c", "ant1/c"),
            // Their item is the changed form of the last one, not of the one that looks a bit alike.
            (
                "k2k//k3k bold//k4k bold",
                "k2k//k3k boldb//k4k bold",
                "k2kk3k bold//ak4k bold//a4a",
                "k2k//k3k boldb//ak4k bold//a4a",
            ),
            // Even a long run of blank lines cannot outweigh the matching heading.
            (
                "# cat//////////////////- cat",
                "# cat//////////////////- cat mine",
                "//////////////////# cat new",
                "//////////////////# cat new//- cat mine",
            ),
            // Two are as like it: the one with the same marker.
            (
                "# k3k the same//- k4k the same",
                "# k3k//the same//- k4k the same",
                "- ak4k tthe same",
                "# k3k//the same//- ak4k tthe same",
            ),
            // One line edited twice, though neither looks like the old one: mine.
            ("a/old/c", "a/xx/c", "a/yy/c", "a/xx/c"),
            ("a//old//c", "a//xx//c", "a//yy//c", "a//xx//c"),
            ("old", "xx", "yy", "xx"),
            ("| c |", "| x |", "| y |", "| x |"),
            // More than one line for one, or several lines: all stay.
            ("a/old/c", "a/xx/zz/c", "a/yy/c", "a/xx/zz/yy/c"),
            ("a/old/gone/c", "a/xx/c", "a/yy/c", "a/yy/xx/c"),
            // No line is deleted: both stay.
            ("a//b", "a/x/b", "a/y/b", "a/y/x/b"),
            // A new item renumbers the others, which is no change of theirs.
            (
                "1. a/2. bee",
                "1. a/2. bee1",
                "1. a/2. new/3. bee",
                "1. a/2. new/2. bee1",
            ),
            ("1. a/2. b", "1. a/2. bx", "3. a/4. b", "3. a/2. bx"),
            (
                "9. a/10. bee",
                "9. a/10. bee1",
                " 9. a1/10. bee",
                " 9. a1/10. bee1",
            ),
            (" 9. ant/10. b", "9. ant", " 9. ant1/10. b", " 9. ant1"),
            // One row, two cells.
            ("| c | d |", "| cx | d |", "| c | dy |", "| cx | dy |"),
            (
                r"| c \| d | e |",
                r"| c \| dx | e |",
                r"| c \| d | ey |",
                r"| c \| dx | ey |",
            ),
            ("| c | d |", "| cx | d |", "| cy | d |", "| cx | d |"),
            ("a/b/c", "a/b/c", "", ""),
            // A table written without spaces says the same, whatever is changed in it.
            (
                "| Alice | Pending |",
                "|Alice|Pending|",
                "| Alice | Done |",
                "| Alice | Done |",
            ),
            (
                "| a | b |/| --- | --- |/| c | d |",
                "|a|b|n|/|-|-|-|/|c|d|42|",
                "| a | b |/| --- | --- |/| c | dy |",
                "|a|b|n|/|-|-|-|/| c | dy |42|",
            ),
            // Only the row under the header says nothing by how many dashes it has.
            (
                "| N | Q |/| --- | --- |/| Al | :- |",
                "| N | Q |/| --- | --- |/| Al! | :- |",
                "| N | Q |/| --- | --- |/| Al | :-- |",
                "| N | Q |/| --- | --- |/| Al! | :-- |",
            ),
            (
                "|N|Q|/|-|-|/|-|-|",
                "|N|Q|/|---|---|/|--|-|",
                "|N|Q|/|-|:-|/|-|---|",
                "|N|Q|/|-|:-|/|--|---|",
            ),
            (
                "|N|Q|/|-|-|/|-|-|/|-|-|",
                "|N|Q|/|-|-|/|-|-|",
                "|N|Q|/|-|-|/|-|-|/|-|---|",
                "|N|Q|/|-|-|/|-|-|/|-|---|",
            ),
            // Rows without a `|` at their ends and with fewer cells than the header.
            ("A|B/|-|-|", "A|B/|---|---|", "A|B/|:-|-|", "|A|B|/|:-|-|"),
            (
                "|A|B|/|-|-|/|a|",
                "|A|B|/|-|-|/|ax|",
                "|A|B|/|-|-|/|a|b|",
                "|A|B|/|-|-|/|ax|b|",
            ),
            (
                "A|B/-|-/a|b",
                "A|B/-|-/ax|b",
                "A|B/-|-/a|by",
                "|A|B|/|-|-|/|ax|by|",
            ),
            (
                "> A|B/> -|-/> a|b/> - c|d",
                "> A|B/> -|-/> ax|b/> - cx|d",
                "> A|B/> -|-/> a|by/> - c|dy",
                "> |A|B|/> |-|-|/> |ax|by|/> - cx|d",
            ),
            // Code says its numbers and how far in it stands, but not how far in its block does.
            (
                "~~~/1. a/~~~",
                "~~~/2. a/~~~",
                "~~~/1. b/~~~",
                "~~~/2. a/~~~",
            ),
            ("~~~/a/~~~", "~~~/  a/~~~", "~~~/b/~~~", "~~~/  a/~~~"),
            (
                "9. ~~~/   a/   b/   ~~~",
                "10. ~~~/    a/    b/    ~~~",
                "9. ~~~/   a/   c/   ~~~",
                "10. ~~~/    a/   c/    ~~~",
            ),
            // In a code block a row is a line.
            (
                "~~~/|A|B|/~~~",
                "~~~/|X|B|/~~~",
                "~~~/|A|Y|/~~~",
                "~~~/|X|B|/~~~",
            ),
            (
                "~~~/~~~/|A|B|",
                "~~~/~~~/|X|B|",
                "~~~/~~~/|A|Y|",
                "~~~/~~~/|X|Y|",
            ),
            // One line rewritten by one and changed a little by the other.
            ("Draft", "Approved", "Draft!", "Approved"),
            ("Draft", "Draft!", "Approved", "Draft!"),
            // The empty line of a quote is no line that says where its neighbour went.
            (
                "> ant/>/> bee [x]",
                "> cat/>/> ant//bee [x y]",
                "> a1ant/>/> bee [x]",
                "> cat/>/> a1ant//bee [x y]",
            ),
        ] {
            assert_eq!(
                merged(base, mine, theirs),
                result,
                "{base:?} {mine:?} {theirs:?}"
            );
        }
    }

    /// `;` parts the rows; the second is the one under the header, `-` standing for `---`.
    fn table(rows: &str) -> String {
        let cell = |c: &str| if c == "-" { " --- " } else { c }.to_owned();
        let row = |r: &str| {
            let cells: Vec<String> = r.split(',').map(cell).collect();
            format!("|{}|", cells.join("|"))
        };
        rows.split(';').map(row).collect::<Vec<_>>().join("/")
    }

    #[test]
    fn columns_are_matched_over_the_whole_table() {
        for (base, mine, theirs, result) in [
            // A column at the end, the middle and the start, and a cell.
            (
                "a,b;-,-;c,d",
                "a,b,n;-,-,-;c,d,m",
                "a,b;-,-;c,dy",
                "a,b,n;-,-,-;c,dy,m",
            ),
            (
                "a,b;-,-;c,d",
                "a,b;-,-;cx,d",
                "a,n,b;-,-,-;c,m,d",
                "a,n,b;-,-,-;cx,m,d",
            ),
            (
                "a,b;-,-;c,d",
                "n,a,b;-,-,-;m,c,d",
                "a,b;-,-;c,dy",
                "n,a,b;-,-,-;m,c,dy",
            ),
            (
                "a,b,e;-,-,-;c,d,f",
                "b,e;-,-;d,f",
                "a,b,e;-,-,-;c,dy,f",
                "b,e;-,-;dy,f",
            ),
            (
                "a,b,e;-,-,-;c,d,f",
                "a,b,e;-,-,-;cx,d,f",
                "a,e;-,-;c,f",
                "a,e;-,-;cx,f",
            ),
            (
                "a,b,e;-,-,-;c,d,f",
                "a,b;-,-;c,d",
                "a,b,e;-,-,-;cy,d,f",
                "a,b;-,-;cy,d",
            ),
            // The column goes with what the other changed in it.
            ("a,b;-,-;c,d", "b;-;d", "a,b;-,-;cy,d", "b;-;d"),
            ("a,b;-,-;c,d", "a,b;-,-;cx,d", "b;-;d", "b;-;d"),
            // A cell both changed is mine.
            (
                "a,b;-,-;c,d",
                "a,b,n;-,-,-;cx,d,m",
                "a,b;-,-;cy,d",
                "a,b,n;-,-,-;cx,d,m",
            ),
            // Both add one, at one place or two; the same one counts once.
            ("a;-;c", "a,n;-,-;c,m", "a,t;-,-;c,u", "a,t,n;-,-,-;c,u,m"),
            (
                "a,b;-,-;c,d",
                "a,b,n;-,-,-;c,d,m",
                "t,a,b;-,-,-;u,c,d",
                "t,a,b,n;-,-,-,-;u,c,d,m",
            ),
            ("a;-;c", "a,n;-,-;c,m", "a,n;-,-;c,m", "a,n;-,-;c,m"),
            // Both ends of every row are new.
            (
                "a,b;-,-;c,d",
                "a,b;-,-;c,dx",
                "s,a,b,t;-,-,-,-;u,c,d,v",
                "s,a,b,t;-,-,-,-;u,c,dx,v",
            ),
            // One removes, the other adds.
            ("a,b;-,-;c,d", "b;-;d", "a,b,n;-,-,-;c,d,m", "b,n;-,-;d,m"),
            // Rows only one side put in.
            (
                "a,b;-,-;c,d",
                "a,b,n;-,-,-;c,d,m",
                "a,b;-,-;c,d;e,f",
                "a,b,n;-,-,-;c,d,m;e,f,  ",
            ),
            ("a,b;-,-;c,d", "b;-;d", "a,b;-,-;c,d;e,f", "b;-;d;f"),
            // Mine rewrote a column's name and added one; their cell stays.
            (
                "Name,Status;-,-;Alice,Pending",
                "Name,Phase,Cost;-,-,-;Alice,Done,42",
                "Name,Status;-,-;Alice!,Pending",
                "Name,Phase,Cost;-,-,-;Alice!,Done,42",
            ),
            // A row rewritten and widened by mine is still that row.
            (
                "Name,Status;-,-;Alice,Pending",
                "Name,Status,Cost;-,-,-;Bob,Pending,42",
                "Name,Status;-,-;Alice,Done",
                "Name,Status,Cost;-,-,-;Bob,Done,42",
            ),
            // Words that repeat down a column, as a status does.
            (
                "ID,Status;-,-;A,Open;B,Awaiting approval",
                "ID,Status,Cost;-,-,-;A,Open,42;B,Awaiting approval,99",
                "ID,Status;-,-;A,Awaiting approval;B,Done",
                "ID,Status,Cost;-,-,-;A,Awaiting approval,42;B,Done,99",
            ),
            (
                "ID,Status;-,-;Al,Awaiting approval",
                "ID,Status;-,-;Carol,Awaiting approval;Al,Done",
                "ID,Status;-,-;Ali,Awaiting approval",
                "ID,Status;-,-;Carol,Awaiting approval;Ali,Done",
            ),
            // A column at one end, the first cell of theirs and the last of mine.
            (
                "a,b;-,-;c,d",
                "a,b;-,-;c,dy",
                "a,b,n;-,-,-;cx,d,t",
                "a,b,n;-,-,-;cx,dy,t",
            ),
            // A row one deleted stays only where the other wrote in its new column.
            ("a;-;c;e", "a;-;c", "a,n;-,-;c,m;e,u", "a,n;-,-;c,m;e,u"),
            ("a;-;c;e", "a;-;c", "a,n;-,-;c,m;e,  ", "a,n;-,-;c,m"),
            (
                r"a \| z,b;-,-;c,d",
                r"a \| z,b,n;-,-,-;c,d,m",
                r"a \| z,b;-,-;c \| y,d",
                r"a \| z,b,n;-,-,-;c \| y,d,m",
            ),
        ] {
            let [base, mine, theirs, result] = [base, mine, theirs, result].map(table);
            assert_eq!(
                merged(&base, &mine, &theirs),
                result,
                "{base:?} {mine:?} {theirs:?}"
            );
        }
    }

    #[test]
    fn rows_and_columns_are_told_apart_the_same_way_in_either_order() {
        for (base, one, other, result) in [
            // A column's name says which it is, whatever values repeat.
            (
                "|Name|Price|;|-|-|;|A|0|;|B|0|;|C|0|;|D|0|;|E|9|",
                "|Name|Price|;|-|-|;|A|0|;|B|0|;|C|0|;|D|0|;|E|10|",
                "|Name|Tax|Price|;|-|-|-|;|A|0|4|;|B|0|5|;|C|0|6|;|D|0|7|;|E|1|9|",
                "|Name|Tax|Price|;|-|-|-|;|A|0|4|;|B|0|5|;|C|0|6|;|D|0|7|;|E|1|10|",
            ),
            // A first cell that repeats names no row; of rows as alike, the one alike further left.
            (
                "|Team|Name|Status|Cost|;|-|-|-|-|;|A|Alice|Open|10|",
                "|Team|Name|Status|Cost|;|-|-|-|-|;|A|Chris|Open|10|;|A|Alice|Done|10|",
                "|Team|Name|Status|Cost|;|-|-|-|-|;|A|Alice|Open|15|",
                "|Team|Name|Status|Cost|;|-|-|-|-|;|A|Chris|Open|10|;|A|Alice|Done|15|",
            ),
            // Spaces after a row's last `|` say nothing.
            (
                "| Name | Status |;|-|-|",
                "| Person | Status |  ",
                "| Name | Stage |",
                "| Person | Stage |",
            ),
            // A name made longer is still that row.
            (
                "|Name|Team|Cost|;|-|-|-|;|Alice|Red|1|",
                "|Name|Team|Cost|;|-|-|-|;|Chris|Red|1|;|Alice Smith|Blue|1|",
                "|Name|Team|Cost|;|-|-|-|;|Alice|Red|2|",
                "|Name|Team|Cost|;|-|-|-|;|Chris|Red|1|;|Alice Smith|Blue|2|",
            ),
        ] {
            let [base, one, other, result] =
                [base, one, other, result].map(|t| t.replace(';', "\n"));
            // The row of dashes stands under the header in every form.
            let form = |t: &str| match t.contains("\n") {
                true => t.to_owned(),
                false => format!("{t}\n|-|-|"),
            };
            let [base, one, other, result] = [base, one, other, result].map(|t| form(&t));
            for (mine, theirs) in [(&one, &other), (&other, &one)] {
                assert_eq!(lines(&base, mine, theirs), result, "{mine}\n{theirs}");
            }
        }
    }

    #[test]
    fn a_long_table_with_a_new_column_keeps_one_row_each() {
        for count in [499, 1000] {
            let table = |wide: bool, changed: &str| {
                let mut rows = vec![if wide { "|a|b|n|" } else { "|a|b|" }.to_owned()];
                rows.push(if wide { "|-|-|-|" } else { "|-|-|" }.to_owned());
                for i in 0..count {
                    let b = if i == 7 { changed } else { "b" };
                    let n = if wide { "m|" } else { "" };
                    rows.push(format!("|k{i}|{b}{i}|{n}"));
                }
                rows.join("\n")
            };
            let result = lines(&table(false, "b"), &table(true, "b"), &table(false, "x"));
            assert_eq!(result, table(true, "x"), "{count} rows");
        }
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }

        /// One of `from` that nobody in this round has had.
        fn unused(&mut self, from: &[&str], used: &mut BTreeSet<String>) -> String {
            loop {
                let one = from[self.below(from.len())];
                let more = if used.len() < from.len() {
                    0
                } else {
                    self.below(90)
                };
                let one = if more == 0 {
                    one.to_owned()
                } else {
                    format!("{one}{more}")
                };
                if used.insert(one.clone()) {
                    return one;
                }
            }
        }
    }

    const NAMES: [&str; 18] = [
        "-", "---", ":-", "--:", "Al", "Ali", "Alan", "Alice", "Bo", "Bob", "Bea", "Carol", "Caro",
        "Cara", "Dan", "Dana", "Eve", "Eva",
    ];
    const HEADS: [&str; 10] = [
        "Status", "Cost", "Owner", "Note", "Due", "Phase", "Team", "Size", "Tag", "State",
    ];
    const VALUES: [&str; 8] = [
        "Open",
        "Done",
        "Awaiting approval",
        "1",
        "",
        "-",
        "--",
        ":--",
    ];
    /// What a column put in holds: small numbers, which repeat.
    const SMALL: [&str; 3] = ["0", "1", ""];
    /// A column before the names, whose words repeat.
    const TEAM: u32 = 9;

    /// A table as somebody means it: rows and columns have numbers of their own, whatever they
    /// say. Row 0 is the header, column 0 the names, which may stand second.
    #[derive(Clone)]
    struct Grid {
        columns: Vec<u32>,
        rows: Vec<u32>,
        cells: BTreeMap<(u32, u32), String>,
    }

    impl Grid {
        fn says(&self, row: u32, column: u32) -> &str {
            self.cells.get(&(row, column)).map_or("", |c| c)
        }

        fn values(&self) -> Vec<Vec<String>> {
            let row = |&r: &u32| {
                self.columns
                    .iter()
                    .map(|&c| self.says(r, c).to_owned())
                    .collect()
            };
            self.rows.iter().map(row).collect()
        }

        /// Written as the editor does, compactly, or without the `|`s and empty cells at a
        /// row's ends where that says the same.
        fn text(&self, form: usize) -> String {
            let line = |cells: Vec<String>| {
                let pad = |c: &String| match form {
                    1 => c.clone(),
                    _ => format!(" {c} "),
                };
                let full = |cells: &[String]| {
                    format!("|{}|", cells.iter().map(pad).collect::<Vec<_>>().join("|"))
                };
                let words = cells.iter().rposition(|c| !c.is_empty()).unwrap_or(0) + 1;
                let header = cells == self.values()[0];
                match form {
                    2 if words > 1 && !["", "-"].contains(&&*cells[0]) => {
                        if header && words < cells.len() {
                            return full(&cells);
                        }
                        cells[..words].join(" | ")
                    }
                    2 if !header => full(&cells[..words]),
                    _ => full(&cells),
                }
            };
            let mut out: Vec<String> = self.values().into_iter().map(line).collect();
            let dash = if form == 1 { "-" } else { "---" };
            out.insert(1, line(vec![dash.to_owned(); self.columns.len()]));
            format!("before\n\n{}\n\nafter", out.join("\n"))
        }
    }

    struct Round {
        base: Grid,
        /// The one that makes one kind of change of the table's shape, and the other.
        sides: [Grid; 2],
    }

    /// Where a row may go in or out: not beside a place the other side used.
    fn free(taken: &[usize], at: usize) -> bool {
        taken.iter().all(|t| t.abs_diff(at) > 1)
    }

    impl Round {
        fn new(random: &mut Random) -> Self {
            let mut used = BTreeSet::new();
            let mut base = Grid {
                columns: (0..2 + random.below(3) as u32).collect(),
                rows: (0..2 + random.below(5) as u32).collect(),
                cells: BTreeMap::new(),
            };
            if random.below(4) == 0 {
                base.columns.insert(0, TEAM);
                used.insert("Team".to_owned());
            }
            for &r in &base.rows {
                for &c in &base.columns {
                    let word = match (r, c) {
                        (0, 0) => "Name".to_owned(),
                        (0, TEAM) => "Team".to_owned(),
                        (_, TEAM) => ["A", "B"][random.below(2)].to_owned(),
                        (0, _) => random.unused(&HEADS, &mut used),
                        (_, 0) => random.unused(&NAMES, &mut used),
                        _ => VALUES[random.below(VALUES.len())].to_owned(),
                    };
                    base.cells.insert((r, c), word);
                }
            }
            let mut sides = [base.clone(), base.clone()];
            let [shape, other] = &mut sides;
            let mut id = 10;
            // Places among the base's body rows where a side put rows in or took them out.
            let mut taken = Vec::new();
            let kind = random.below(5);
            for _ in 0..1 + random.below(2) {
                id += 1;
                match kind {
                    0 => {
                        shape
                            .columns
                            .insert(random.below(shape.columns.len() + 1), id);
                        for &r in &shape.rows {
                            let word = match r {
                                0 => random.unused(&HEADS, &mut used),
                                _ => SMALL[random.below(SMALL.len())].to_owned(),
                            };
                            shape.cells.insert((r, id), word);
                        }
                    }
                    1 | 2 if shape.columns.len() > 1 => {
                        let column = random.below(shape.columns.len());
                        if shape.columns[column] == 0 {
                            break;
                        }
                        if kind == 1 {
                            shape.columns.remove(column);
                        } else {
                            let head = random.unused(&HEADS, &mut used);
                            shape.cells.insert((0, shape.columns[column]), head);
                        }
                        break;
                    }
                    3 => {
                        let at = 1 + random.below(shape.rows.len());
                        let before = shape.rows.get(at).copied();
                        taken.push(
                            base.rows
                                .iter()
                                .position(|&r| Some(r) == before)
                                .unwrap_or(base.rows.len()),
                        );
                        shape.rows.insert(at, id);
                        for &c in &shape.columns {
                            let word = match c {
                                0 => random.unused(&NAMES, &mut used),
                                TEAM => ["A", "B"][random.below(2)].to_owned(),
                                _ => VALUES[random.below(VALUES.len())].to_owned(),
                            };
                            shape.cells.insert((id, c), word);
                        }
                    }
                    4 if shape.rows.len() > 1 => {
                        let row = shape.rows.remove(1 + random.below(shape.rows.len() - 1));
                        taken.extend(base.rows.iter().position(|&r| r == row));
                    }
                    _ => {}
                }
            }
            for _ in 0..random.below(4) {
                if shape.rows.len() > 1 {
                    let row = shape.rows[1 + random.below(shape.rows.len() - 1)];
                    let column = shape.columns[random.below(shape.columns.len())];
                    let word = match column {
                        0 => random.unused(&NAMES, &mut used),
                        TEAM => ["A", "B"][random.below(2)].to_owned(),
                        _ => VALUES[random.below(VALUES.len())].to_owned(),
                    };
                    shape.cells.insert((row, column), word);
                }
            }
            for _ in 0..1 + random.below(4) {
                let row = other.rows[random.below(other.rows.len())];
                let column = other.columns[random.below(other.columns.len())];
                let word = match (row, column) {
                    (0, _) => random.unused(&HEADS, &mut used),
                    (_, 0) => random.unused(&NAMES, &mut used),
                    (_, TEAM) => ["A", "B"][random.below(2)].to_owned(),
                    _ => VALUES[random.below(VALUES.len())].to_owned(),
                };
                other.cells.insert((row, column), word);
            }
            match random.below(6) {
                0 => {
                    let at = 1 + random.below(other.rows.len());
                    if free(&taken, at) {
                        id += 1;
                        other.rows.insert(at, id);
                        for &c in &other.columns {
                            let word = match c {
                                0 => random.unused(&NAMES, &mut used),
                                TEAM => ["A", "B"][random.below(2)].to_owned(),
                                _ => VALUES[random.below(VALUES.len())].to_owned(),
                            };
                            other.cells.insert((id, c), word);
                        }
                    }
                }
                1 if other.rows.len() > 1 => {
                    let at = 1 + random.below(other.rows.len() - 1);
                    if free(&taken, at) {
                        other.rows.remove(at);
                    }
                }
                _ => {}
            }
            Round { base, sides }
        }

        /// The texts do not say which row is which: between two rows that kept their names, a
        /// row went in or out, and for a renamed row another one is as good a partner, by names
        /// that start alike and then equal cells, or by more equal cells.
        fn unclear(&self) -> bool {
            let base = &self.base;
            // A first cell that stands once in both tables names its row. One of the column
            // that repeats, standing so by chance on another row, misleads.
            let chance = |side: &Grid| {
                let once = |table: &Grid, team: &str| {
                    let mut rows = table.rows.iter().filter(|&&r| table.says(r, TEAM) == team);
                    rows.next().copied().filter(|_| rows.next().is_none())
                };
                base.columns[0] == TEAM
                    && ["A", "B"].iter().any(|team| {
                        let (was, is) = (once(base, team), once(side, team));
                        was.is_some() && is.is_some() && was != is
                    })
            };
            if self.sides.iter().any(chance) {
                return true;
            }
            self.sides.iter().any(|side| {
                let kept = |r: &u32| {
                    base.rows.contains(r)
                        && side.rows.contains(r)
                        && base.says(*r, 0) == side.says(*r, 0)
                        && (base.columns[0] != TEAM
                            || base
                                .columns
                                .iter()
                                .all(|&c| base.says(*r, c) == side.says(*r, c)))
                };
                let good = |was: u32, is: u32| {
                    let (a, b) = (base.says(was, 0), side.says(is, 0));
                    let same = base
                        .columns
                        .iter()
                        .filter(|&&c| c != 0)
                        .filter(|&&c| {
                            let word = base.says(was, c);
                            !word.is_empty()
                                && side.columns.contains(&c)
                                && word == side.says(is, c)
                        })
                        .count();
                    // Behind a column that repeats, a name is a cell as any other.
                    let alike = a.chars().take(3).eq(b.chars().take(3));
                    (alike && base.columns[0] != TEAM, same)
                };
                base.rows
                    .split(kept)
                    .zip(side.rows.split(kept))
                    .any(|(was, is)| {
                        let added_or_gone = was.iter().any(|r| !is.contains(r))
                            || is.iter().any(|r| !was.contains(r));
                        let mut renamed = was.iter().filter(|r| is.contains(r));
                        added_or_gone
                            && renamed.any(|&r| {
                                let own = good(r, r);
                                // Better by name or by cells: the two do not agree.
                                let as_good = |it: (bool, usize)| it >= own || it.1 > own.1;
                                let other = |u: &&u32| **u != r;
                                is.iter().filter(other).any(|&u| as_good(good(r, u)))
                                    || was.iter().filter(other).any(|&u| as_good(good(u, r)))
                            })
                    })
            })
        }

        /// What both meant together: every cell at its row and column, and `mine` where both
        /// wrote.
        fn meant(&self, mine: usize) -> Vec<Vec<String>> {
            let [shape, other] = &self.sides;
            let (m, t) = (&self.sides[mine], &self.sides[1 - mine]);
            let changed = |side: &Grid, r: u32| {
                shape
                    .columns
                    .iter()
                    .any(|&c| match self.base.columns.contains(&c) {
                        true => side.rows.contains(&r) && side.says(r, c) != self.base.says(r, c),
                        false => side.rows.contains(&r) && !side.says(r, c).is_empty(),
                    })
            };
            let mut rows = Vec::new();
            let new = |side: &Grid, before: Option<&u32>| {
                let end = before.map_or(side.rows.len(), |b| {
                    side.rows.iter().position(|r| r == b).unwrap_or(0)
                });
                let from = side.rows[..end]
                    .iter()
                    .rposition(|r| self.base.rows.contains(r))
                    .map_or(0, |at| at + 1);
                side.rows[from..end].to_vec()
            };
            for (i, &r) in self.base.rows.iter().enumerate() {
                for side in &self.sides {
                    // A row a side took out has no place of its own there.
                    if side.rows.contains(&r) {
                        let gone = self.base.rows[..i]
                            .iter()
                            .rev()
                            .take_while(|b| !side.rows.contains(b));
                        if gone.count() == 0 {
                            rows.extend(new(side, Some(&r)));
                        }
                    }
                }
                let stays = match (shape.rows.contains(&r), other.rows.contains(&r)) {
                    (true, true) => true,
                    (true, false) => changed(shape, r),
                    (false, true) => changed(other, r),
                    (false, false) => false,
                };
                if stays {
                    rows.push(r);
                }
            }
            for side in &self.sides {
                rows.extend(new(side, None));
            }
            let cell = |r: u32, c: u32| {
                if !self.base.rows.contains(&r) || !self.base.columns.contains(&c) {
                    let side = if self.base.rows.contains(&r) || shape.rows.contains(&r) {
                        shape
                    } else {
                        other
                    };
                    return side.says(r, c).to_owned();
                }
                let was = self.base.says(r, c);
                let is = |side: &Grid| match side.rows.contains(&r) {
                    true => side.says(r, c).to_owned(),
                    false => was.to_owned(),
                };
                match is(m) {
                    mine if mine != was => mine,
                    _ => is(t),
                }
            };
            rows.iter()
                .map(|&r| shape.columns.iter().map(|&c| cell(r, c)).collect())
                .collect()
        }
    }

    /// The cells of a merged table, trimmed, without the row of dashes.
    fn read_table(text: &str) -> Vec<Vec<String>> {
        let mut rows: Vec<Vec<String>> = text
            .lines()
            .filter(|l| l.contains('|'))
            .map(|l| {
                let l = l.trim();
                let l = l.strip_prefix('|').unwrap_or(l);
                let cells = l.strip_suffix('|').unwrap_or(l).split('|');
                cells.map(|c| c.trim().to_owned()).collect()
            })
            .collect();
        let width = rows.first().map_or(0, Vec::len);
        rows.iter_mut()
            .for_each(|r| r.resize(width.max(r.len()), String::new()));
        if rows.len() > 1 && rows[1].iter().all(|c| c.starts_with('-')) {
            rows.remove(1);
        }
        rows
    }

    /// `TABLE_ROUNDS` and `TABLE_SEED` run it longer and elsewhere.
    #[test]
    fn two_edits_of_a_table_end_as_both_meant() {
        let number =
            |name: &str, or: u64| std::env::var(name).map_or(or, |v| v.parse().expect("a number"));
        let (first, rounds) = (number("TABLE_SEED", 1), number("TABLE_ROUNDS", 3_000));
        let (mut unclear, mut wrong) = (0, 0);
        let mut shown = String::new();
        for seed in first..first + rounds {
            let mut random = Random(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1);
            let round = Round::new(&mut random);
            if round.unclear() {
                unclear += 1;
                continue;
            }
            let mine = random.below(2);
            let forms = [(); 3].map(|()| [0, 0, 1, 2][random.below(4)]);
            let base = round.base.text(forms[2]);
            let ours = round.sides[mine].text(forms[0]);
            let theirs = round.sides[1 - mine].text(forms[1]);
            let merged = lines(&base, &ours, &theirs);
            if read_table(&merged) != round.meant(mine) {
                wrong += 1;
                let this = format!(
                    "seed {seed}\nbase\n{base}\nmine\n{ours}\ntheirs\n{theirs}\nmerged\n{merged}\nmeant {:?}",
                    round.meant(mine)
                );
                if shown.is_empty() || this.len() < shown.len() {
                    shown = this;
                }
            }
        }
        println!("{unclear} of {rounds} rounds left out");
        assert!(
            unclear * 12 < rounds,
            "{unclear} of {rounds} rounds left out"
        );
        assert_eq!(
            wrong, 0,
            "{wrong} of {rounds} rounds wrong; the shortest:\n{shown}"
        );
    }

    #[test]
    fn a_row_is_one_line_in_a_code_block_only() {
        for (before, code) in [
            ("~~~", true),
            ("```rust", true),
            ("- ```", true),
            ("* ```", true),
            ("12. > ~~~", true),
            ("> ```", true),
            // Not what closes it: another mark, fewer of them, words behind them.
            ("```/~~~", true),
            ("````/```", true),
            ("```/``` x", true),
            ("~~~/~~~", false),
            ("```/~~~/```", false),
            ("````/```/`````", false),
            ("- ```/  ```", false),
            ("```/> ```", true),
            ("```/    ```", true),
            ("```/```\u{a0}", true),
            ("> ```/> ```", false),
            ("1234567890. ```", false),
            // As Windows ends its lines.
            ("```\r/x\r/```\r", false),
            ("```\r/x\r", true),
            ("``` a `b`", false),
            ("``", false),
        ] {
            let text = |row: &str| format!("{before}/{row}");
            assert_eq!(
                merged(&text("|A|B|"), &text("|X|B|"), &text("|A|Y|")),
                text(if code { "|X|B|" } else { "|X|Y|" }),
                "{before}"
            );
        }
    }

    #[test]
    fn a_long_text_keeps_far_apart_changes() {
        let base: Vec<String> = (0..5000).map(|i| format!("line {i}")).collect();
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        mine[10] = "line mine".into();
        mine.insert(4000, "put".into());
        theirs[4990] = "line theirs".into();
        theirs.remove(20);
        let text = lines(&base.join("\n"), &mine.join("\n"), &theirs.join("\n"));
        let mut expected = mine.clone();
        expected[4991] = "line theirs".into();
        expected.remove(20);
        assert_eq!(text, expected.join("\n"));
    }
}
