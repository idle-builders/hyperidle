//! One three-way merge of two edits of a Markdown text, by lines. The editor and the runner,
//! for an agent's file, must decide the same.

use std::borrow::Cow;
use std::collections::HashSet;

/// Past this many differences the stretch between the first and last one counts as replaced.
const FAR: usize = 1000;
/// Past this many pairs nothing in a replaced stretch is paired.
const PAIRS: usize = 250_000;

/// A change one side made is taken, changes of different lines both stay, and one both made
/// counts once. A line both changed is mine; one that was deleted by one and changed by the
/// other stays, changed. What both put in at one place stays, theirs first.
pub fn lines(base: &str, mine: &str, theirs: &str) -> String {
    let [mut base, mine, theirs] = [base, mine, theirs].map(|s| s.split('\n').collect::<Vec<_>>());
    if base == [""] && mine != [""] && theirs != [""] {
        base.clear();
    }
    let mut texts = [base, mine, theirs].map(|lines| lines.into_iter().map(Cow::from).collect());
    same_columns(&mut texts);
    let [base, mine, theirs] = texts
        .each_ref()
        .map(|t: &Vec<Cow<str>>| t.iter().map(|l| &**l).collect::<Vec<_>>());
    let (m, t) = (changes(&base, &mine), changes(&base, &theirs));
    let moved = moved_into_lost(&base, [&mine, &theirs], [&m, &t]);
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
        let ours: Vec<&str> = m.put[i].iter().map(|&j| mine[j]).collect();
        let mut others: Vec<&str> = t.put[i].iter().map(|&j| theirs[j]).collect();
        // Both put one line in place of the same one: it is that line edited twice.
        let one = |s: &Changes, side: &[&str]| {
            let beside = |n: usize| n >= base.len() || s.to[n].is_some();
            s.to[i].is_none()
                && s.put[i].len() == 1
                && !side[s.put[i][0]].trim().is_empty()
                && s.put[i + 1].is_empty()
                && beside(i.wrapping_sub(1))
                && beside(i + 1)
        };
        if base.get(i).is_some_and(|l| !l.trim().is_empty()) && one(&m, &mine) && one(&t, &theirs) {
            others.clear();
        }
        // What both put in alike, at the start or the end, counts once, but not the blank lines
        // that part the rest of theirs from the rest of mine.
        let alike = |(a, b): &(&&str, &&str)| key(a) == key(b);
        let blank = |l: &&&str| l.trim().is_empty();
        let mut start = ours.iter().zip(&others).take_while(alike).count();
        let (a, b) = (&ours[start..], &others[start..]);
        let mut end = a.iter().rev().zip(b.iter().rev()).take_while(alike).count();
        if end < a.len().min(b.len()) {
            end -= a[a.len() - end..].iter().take_while(blank).count();
            start -= ours[..start].iter().rev().take_while(blank).count();
        }
        out.extend(others[..others.len() - end].iter().map(|&l| l.into()));
        // Two writers' first words are two paragraphs.
        if base.is_empty()
            && start == 0
            && end == 0
            && others.last().is_some_and(|l| !l.trim().is_empty())
            && ours.first().is_some_and(|l| !l.trim().is_empty())
        {
            out.push("".into());
        }
        out.extend(ours[start..].iter().map(|&l| l.into()));
        let Some(&was) = base.get(i) else {
            break;
        };
        saved = match (m.to[i].map(|j| mine[j]), t.to[i].map(|j| theirs[j])) {
            (Some(mine), Some(theirs)) => {
                out.push(if mine == was {
                    theirs.into()
                } else if key(theirs) == key(was) {
                    mine.into()
                } else if key(mine) == key(was) {
                    theirs.into()
                } else {
                    cells(was, mine, theirs).map_or(mine.into(), Cow::from)
                });
                false
            }
            (Some(kept), None) | (None, Some(kept)) => {
                let (side, moved) = match m.to[i] {
                    Some(_) => (&m, moved[i]),
                    None => (&t, false),
                };
                let blank = kept.trim().is_empty();
                let stays = moved || saved && blank || stays(kept, was, side, i);
                if stays {
                    keep(&mut out, kept);
                }
                stays && !blank
            }
            (None, None) => false,
        };
    }
    out.join("\n")
}

/// Whether a line one side deleted stays: the other changed it, or it is a blank line beside
/// lines that side put in, which would run together without it.
fn stays(kept: &str, was: &str, side: &Changes, i: usize) -> bool {
    let parts = !side.put[i].is_empty() || !side.put[i + 1].is_empty();
    key(kept) != key(was) || kept.trim().is_empty() && parts
}

/// Which lines they deleted by joining them to one that loses to mine: the words stand nowhere
/// else, so these stay, with all they deleted around them.
fn moved_into_lost(base: &[&str], sides: [&[&str]; 2], [m, t]: [&Changes; 2]) -> Vec<bool> {
    let line = |side: usize, to: Option<usize>| to.map(|j| sides[side][j]);
    let mut out = vec![false; base.len()];
    let mut from = 0;
    // Their changes in stretches, each up to a line they left alone.
    while from < base.len() {
        let same = |i: usize| line(1, t.to[i]).is_some_and(|l| key(l) == key(base[i]));
        let to = (from..base.len()).find(|&i| same(i)).unwrap_or(base.len());
        let gone: Vec<&str> = (from..to)
            .filter(|&i| t.to[i].is_none())
            .map(|i| words(base[i]))
            .filter(|w| !w.is_empty())
            .collect();
        let took = (from..to).any(|i| {
            let (mine, theirs) = (line(0, m.to[i]), line(1, t.to[i]));
            mine.zip(theirs).is_some_and(|(mine, theirs)| {
                key(mine) != key(base[i])
                    && key(mine) != key(theirs)
                    && gone.iter().any(|w| theirs.contains(w))
            })
        });
        out[from..to].fill(took);
        from = to + 1;
    }
    out
}

/// A line without the number of an ordered list item, as one new item renumbers all after it,
/// and without the spaces around it: a tenth item moves all others in by one. Lines of code that
/// differ only in such a number count as one line too.
fn key(line: &str) -> (Option<usize>, &str) {
    let line = line.trim();
    let item = line.trim_start_matches([' ', '>']);
    let rest = item.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() < item.len() && (rest.starts_with(". ") || rest.starts_with(") ")) {
        let quotes = line[..line.len() - item.len()].matches('>').count();
        (Some(quotes), rest)
    } else {
        (None, line)
    }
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
        escaped = c == '\\' && !escaped;
    }
    (out.len() > 2).then_some(out)
}

/// A table of a text: its first line and its rows' parts. The second row is the one of dashes.
type Table = (usize, Vec<Vec<String>>);

fn tables(text: &[Cow<str>]) -> Vec<Table> {
    let dashes =
        |cell: &String| cell.contains('-') && cell.trim_matches([' ', '-', ':']).is_empty();
    let parts = |line: &Cow<str>| split(line.trim_end());
    let mut out = Vec::new();
    let mut from = 0;
    while from + 1 < text.len() {
        // A row of dashes under it makes a line the start of a table.
        let second = parts(&text[from + 1]);
        if !second.is_some_and(|r| r[1..r.len() - 1].iter().all(dashes))
            || parts(&text[from]).is_none()
        {
            from += 1;
            continue;
        }
        let rows: Vec<_> = text[from..].iter().map_while(parts).collect();
        let next = from + rows.len();
        // A line with a `|` right after them may be a row we cannot read.
        let whole = text.get(next).is_none_or(|l| !l.contains('|'));
        if whole && rows.iter().all(|r| r.len() == rows[0].len()) {
            out.push((from, rows));
        }
        from = next;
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

/// Which column of `side` is which of `base`, judged by all rows that correspond; `None` for a
/// new one. Nothing when that cannot be said.
fn columns(base: &[Vec<String>], side: &[Vec<String>]) -> Option<Vec<Option<usize>>> {
    let (width, wide) = (base[0].len() - 2, side[0].len() - 2);
    // A side as wide as the base changed no column, whatever moved between its cells.
    if width == wide {
        return Some((0..width).map(Some).collect());
    }
    let [a, b] = [base, side].map(worded);
    // The first two rows of both are the header and the dashes.
    let rows = pairs_by(base.len(), side.len(), |i, j| match (i, j) {
        (0, 0) | (1, 1) => usize::MAX / 4,
        _ => a[i].iter().filter(|c| b[j].contains(c)).count(),
    });
    let matched = pairs_by(width, wide, |x, y| {
        let like = |&(i, j): &(usize, usize)| {
            let (a, b) = (base[i][x + 1].trim(), side[j][y + 1].trim());
            let like = match () {
                _ if i == 1 => 0,
                _ if a == b && a.is_empty() => 1,
                _ if a == b => 100,
                _ if likeness(a, b, true) > 0 => 10,
                _ => 0,
            };
            // The header names its column.
            if i == 0 { like * base.len() } else { like }
        };
        rows.iter().map(like).sum()
    });
    let mut out = vec![None; wide];
    let (mut x, mut y) = (0, 0);
    for (m, n) in matched.into_iter().chain([(width, wide)]) {
        // As many columns on both sides between two sure ones: they were written over.
        if m - x == n - y {
            (y..n).zip(x..m).for_each(|(y, x)| out[y] = Some(x));
        } else if m > x && n > y {
            return None;
        }
        if n < wide {
            out[n] = Some(m);
        }
        (x, y) = (m + 1, n + 1);
    }
    Some(out)
}

/// Gives all three forms of a table the same columns where a side put one in or took one out,
/// so that the rows merge cell by cell.
fn same_columns(texts: &mut [Vec<Cow<str>>; 3]) {
    let found = texts.each_ref().map(|t| tables(t));
    let [were, mine, theirs] = found
        .each_ref()
        .map(|f| f.iter().map(|t| t.1[0].len()).collect::<Vec<_>>());
    // Tables as wide as they were merge row by row.
    if were == mine && were == theirs {
        return;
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
        let (Some(m), Some(t)) = (columns(base, mine), columns(base, theirs)) else {
            continue;
        };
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
        for (k, (from, rows)) in forms.into_iter().enumerate() {
            for (i, row) in rows.iter().enumerate() {
                let none = if i == 1 { " --- " } else { "  " };
                let cells = layout.iter().map(|c| c[k].map_or(none, |y| &row[y + 1]));
                let parts: Vec<&str> = [&*row[0]].into_iter().chain(cells).chain([""]).collect();
                texts[k][from + i] = parts.join("|").into();
            }
        }
    }
}

/// Two forms of one table row, cell by cell.
fn cells(base: &str, mine: &str, theirs: &str) -> Option<String> {
    let (base, mine, theirs) = (split(base)?, split(mine)?, split(theirs)?);
    if mine.len() != base.len() || theirs.len() != base.len() {
        return None;
    }
    let cell = |((b, m), t): ((&String, String), String)| if m == *b { t } else { m };
    let row: Vec<String> = base.iter().zip(mine).zip(theirs).map(cell).collect();
    Some(row.join("|"))
}

struct Changes {
    /// What each line of the base became.
    to: Vec<Option<usize>>,
    /// What is new before each line of the base, and at its end.
    put: Vec<Vec<usize>>,
}

fn changes(base: &[&str], side: &[&str]) -> Changes {
    let mut out = Changes {
        to: vec![None; base.len()],
        put: vec![Vec::new(); base.len() + 1],
    };
    let (mut i, mut j) = (0, 0);
    let keys = [base, side].map(|lines| lines.iter().map(|l| key(l)).collect::<Vec<_>>());
    let equal = same(&keys[0], &keys[1]);
    // A blank line with nothing equal right beside it says nothing about what became of what:
    // paired by itself it would part a line from its changed form.
    let words = |i: usize| !base[i].trim().is_empty();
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
    let anchors: Vec<(usize, usize)> = (0..equal.len())
        .filter(|&n| firm(n))
        .map(|n| equal[n])
        .collect();
    for (a, b) in anchors.into_iter().chain([(base.len(), side.len())]) {
        let mut next = (i, j);
        let matches = pairs_by(a - i, b - j, |x, y| {
            let (left, right) = (keys[0][i + x], keys[1][j + y]);
            likeness(left.1, right.1, left.0 == right.0)
        });
        for (x, y) in matches {
            let (x, y) = (i + x, j + y);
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
fn likeness(a: &str, b: &str, same_item: bool) -> usize {
    // Blank lines only decide between what is as likely without them.
    const WORDS: usize = PAIRS.isqrt() + 1;
    if same_item && a == b {
        return (a.len() * 3 * WORDS).max(1);
    }
    let marked = usize::from(same_item && a.chars().next() == b.chars().next());
    let whole = (a, b);
    let [a, b] = [a, b].map(words);
    let (start, end) = ends(a, b);
    // The same start counts double: a joined or split line goes on as its first part.
    let shared = start * 2 + end;
    let close = a == b || shared > 0 && shared * 2 >= a.len().min(b.len());
    if close && !a.is_empty() {
        (shared + marked + 1) * WORDS
    } else {
        widened(whole.0, whole.1) * WORDS
    }
}

/// For two forms of a table row with a new column at both ends, so that each end is empty in
/// one of them: how much stands in the same place in both.
fn widened(a: &str, b: &str) -> usize {
    // Without building anything: asked of every pair of rows that look unlike.
    let empty = |row: &str| {
        let before = row.strip_suffix('|')?.trim_end();
        let first = row.split_once('|')?.1.trim_start();
        Some([first.starts_with('|'), before.ends_with('|')])
    };
    let differ = |(x, y): ([bool; 2], [bool; 2])| x[0] != y[0] && x[1] != y[1];
    if !empty(a).zip(empty(b)).is_some_and(differ) {
        return 0;
    }
    let (Some(a), Some(b)) = (split(a), split(b)) else {
        return 0;
    };
    if a.len() != b.len() {
        return 0;
    }
    let same = a.iter().zip(&b).skip(1).filter(|(a, b)| a == b);
    same.map(|c| c.0.trim().len()).sum()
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
    pairs_by(a.len(), b.len(), |i, j| likeness(a[i], b[j], true))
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
            ("a/old/c", "a/xx/zz/c", "a/yy/c", "a/yy/xx/zz/c"),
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
    fn a_common_short_cell_makes_no_row_of_another() {
        let rows = |first: &str| table(&format!("a,b;-,-;{first};pear,no"));
        // Mine takes one row out and puts another in; theirs writes in the one taken out.
        let result = merged(
            &rows("pineapple,yes"),
            &rows("watermelon,yes"),
            &rows("pineapple,maybe"),
        );
        assert_eq!(
            result,
            table("a,b;-,-;watermelon,yes;pineapple,maybe;pear,no")
        );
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
