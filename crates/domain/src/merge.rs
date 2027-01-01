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
        let others: Vec<&str> = t.put[i].iter().map(|&j| theirs[j]).collect();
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
    // What is in a code block is no table.
    let mut code = false;
    while from + 1 < text.len() {
        let line = text[from].trim_start_matches([' ', '>', '-']);
        if line.starts_with("```") || line.starts_with("~~~") {
            code = !code;
        }
        // A row of dashes under it makes a line the start of a table.
        let second = parts(&text[from + 1]);
        if code
            || !second.is_some_and(|r| r[1..r.len() - 1].iter().all(dashes))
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
    let [a, b] = [base, side].map(worded);
    // The first two rows of both are the header and the dashes.
    let rows = pairs_by(base.len(), side.len(), |i, j| match (i, j) {
        (0, 0) | (1, 1) => usize::MAX / 4,
        _ => a[i].iter().filter(|c| b[j].contains(c)).count(),
    });
    // Sure columns are those with the same or nearly the same words in the same rows; the header
    // names its column, as much as two other rows.
    let matched = pairs_by(width, wide, |x, y| {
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
    let body = changes(&a, &b).to.into_iter().map(|j| j.map(|j| j + 2));
    [Some(0), Some(1)].into_iter().chain(body).collect()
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
    let anchors: Vec<(usize, usize)> = (0..equal.len())
        .filter(|&n| firm(n))
        .map(|n| equal[n])
        .collect();
    for (a, b) in anchors.into_iter().chain([(base.len(), side.len())]) {
        let mut next = (i, j);
        let alike = pairs_by(a - i, b - j, |x, y| {
            let (left, right) = (keys[0][i + x], keys[1][j + y]);
            likeness(left.1, right.1, left.0 == right.0)
        });
        let mut matches = Vec::new();
        let (mut x, mut y) = (i, j);
        for (m, n) in alike
            .into_iter()
            .map(|(m, n)| (i + m, j + n))
            .chain([(a, b)])
        {
            matches.extend(left_over(base, side, x..m, y..n));
            if m < a {
                matches.push((m, n));
            }
            (x, y) = (m + 1, n + 1);
        }
        for (x, y) in matches {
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

/// What is left between two pairs, though unlike: one line with words on both sides is one line
/// changed, and so are as many table rows on both, in order.
fn left_over(
    base: &[&str],
    side: &[&str],
    was: Range<usize>,
    is: Range<usize>,
) -> Vec<(usize, usize)> {
    let worded = |text: &[&str], at: Range<usize>| -> Vec<usize> {
        at.filter(|&k| !blank(text[k])).collect()
    };
    let (a, b) = (worded(base, was), worded(side, is));
    let rows =
        |text: &[&str], at: &[usize]| at.iter().all(|&k| split(text[k].trim_end()).is_some());
    if a.len() == b.len() && (a.len() == 1 || rows(base, &a) && rows(side, &b)) {
        a.into_iter().zip(b).collect()
    } else {
        Vec::new()
    }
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
    // Table rows are alike by the cells they have in the same place, whatever their ends say.
    let cells = if a.ends_with('|') && b.ends_with('|') {
        let same = a.split('|').zip(b.split('|')).filter(|(a, b)| a == b);
        same.map(|c| c.0.trim().len()).sum()
    } else {
        0
    };
    let [a, b] = [a, b].map(words);
    let (start, end) = ends(a, b);
    // The same start counts double: a joined or split line goes on as its first part.
    let shared = start * 2 + end;
    let close = a == b || shared > 0 && shared * 2 >= a.len().min(b.len());
    if close && !a.is_empty() {
        (shared + marked + 1) * WORDS
    } else {
        cells * WORDS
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

    /// A table whose rows and columns have numbers; every cell's word is said once.
    #[derive(Clone)]
    struct Grid {
        columns: Vec<u32>,
        rows: Vec<u32>,
        cells: BTreeMap<(u32, u32), String>,
    }

    impl Grid {
        fn text(&self) -> String {
            let row = |r: &u32| {
                let cells: Vec<&str> = self
                    .columns
                    .iter()
                    .map(|c| &*self.cells[&(*r, *c)])
                    .collect();
                format!("| {} |", cells.join(" | "))
            };
            let mut out: Vec<String> = self.rows.iter().map(row).collect();
            out.insert(1, format!("|{}", " --- |".repeat(self.columns.len())));
            format!("before\n\n{}\n\nafter", out.join("\n"))
        }

        /// One side's edits: it puts columns in, takes them out or renames them, changes cells,
        /// and puts rows in or takes them out. Not both of the last, which would read as a row
        /// written over.
        fn edit(&mut self, random: &mut impl FnMut(usize) -> usize, side: char, id: &mut u32) {
            let (columns, rows) = (random(3), random(2));
            for _ in 0..1 + random(4) {
                *id += 1;
                let new = *id;
                let word = |at: u32| format!("{side}{new}x{at}{side}");
                match random(4) {
                    0 if columns == 0 => {
                        self.columns.insert(random(self.columns.len() + 1), new);
                        for &r in &self.rows {
                            self.cells.insert((r, new), word(r));
                        }
                    }
                    0 if columns == 1 && self.columns.len() > 1 => {
                        self.columns.remove(random(self.columns.len()));
                    }
                    0 if columns == 2 => {
                        let at = self.columns[random(self.columns.len())];
                        self.cells.insert((self.rows[0], at), word(0));
                    }
                    1 if rows == 0 => {
                        self.rows.insert(1 + random(self.rows.len()), new);
                        for &c in &self.columns {
                            self.cells.insert((new, c), word(c));
                        }
                    }
                    1 if self.rows.len() > 1 => {
                        self.rows.remove(1 + random(self.rows.len() - 1));
                    }
                    _ => {
                        let row = self.rows[random(self.rows.len())];
                        let column = self.columns[random(self.columns.len())];
                        self.cells.insert((row, column), word(0));
                    }
                }
            }
        }
    }

    /// `TABLE_ROUNDS` and `TABLE_SEED` run it longer and elsewhere.
    #[test]
    fn two_random_edits_of_a_table_merge_cell_by_cell() {
        let number =
            |name: &str, or: u64| std::env::var(name).map_or(or, |v| v.parse().expect("a number"));
        let (first, rounds) = (number("TABLE_SEED", 1), number("TABLE_ROUNDS", 3_000));
        for seed in first..first + rounds {
            let mut state = seed.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1;
            let mut random = move |n: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % n as u64) as usize
            };
            let mut base = Grid {
                columns: (0..2 + random(3) as u32).collect(),
                rows: (0..2 + random(4) as u32).collect(),
                cells: BTreeMap::new(),
            };
            for &r in &base.rows {
                for &c in &base.columns {
                    base.cells.insert((r, c), format!("k{r}x{c}k"));
                }
            }
            let mut sides = [base.clone(), base.clone()];
            let mut id = 10;
            for (side, name) in sides.iter_mut().zip(['a', 'b']) {
                side.edit(&mut random, name, &mut id);
            }
            // Where a side changed the width, each column it kept must still say one thing of the
            // base: else the text does not tell which of them went.
            let told = |side: &Grid| {
                side.columns.len() == base.columns.len()
                    || side
                        .columns
                        .iter()
                        .filter(|c| base.columns.contains(c))
                        .all(|&c| {
                            side.rows
                                .iter()
                                .any(|&r| base.cells.get(&(r, c)) == Some(&side.cells[&(r, c)]))
                        })
            };
            if !sides.iter().all(told) {
                continue;
            }
            // Either side's text can reach the server first; the other merges into it.
            for [sent, mine] in [[&sides[0], &sides[1]], [&sides[1], &sides[0]]] {
                let (from, theirs, ours) = (base.text(), sent.text(), mine.text());
                let merged = lines(&from, &ours, &theirs);
                let shown = format!(
                    "seed {seed}\nbase\n{from}\nmine\n{ours}\ntheirs\n{theirs}\nmerged\n{merged}"
                );
                // The one who sent takes the result in and then both say the same.
                assert_eq!(lines(&theirs, &theirs, &merged), merged, "{shown}");
                let stays = |c: &u32| {
                    !base.columns.contains(c)
                        || sent.columns.contains(c) && mine.columns.contains(c)
                };
                // Nothing to judge where no column of the base is left.
                if !base.columns.iter().any(stays) {
                    continue;
                }
                let rows: Vec<&str> = merged.lines().filter(|l| l.starts_with('|')).collect();
                let wide: BTreeSet<usize> = rows.iter().map(|r| r.matches('|').count()).collect();
                assert!(wide.len() < 2, "uneven\n{shown}");
                for &r in &base.rows {
                    let of_row = |line: &&&str| {
                        base.columns
                            .iter()
                            .any(|c| line.contains(&base.cells[&(r, *c)]))
                    };
                    assert!(
                        rows.iter().filter(of_row).count() < 2,
                        "row {r} twice\n{shown}"
                    );
                }
                for (side, other) in [(mine, sent), (sent, mine)] {
                    for (&at, word) in &side.cells {
                        let there = side.rows.contains(&at.0) && side.columns.contains(&at.1);
                        let new = base.cells.get(&at) != Some(word);
                        let taken = base.columns.contains(&at.1) && !other.columns.contains(&at.1);
                        // A cell both changed is mine.
                        let clash = std::ptr::eq(side, sent)
                            && other.rows.contains(&at.0)
                            && other.columns.contains(&at.1)
                            && base.cells.contains_key(&at)
                            && other.cells.get(&at) != base.cells.get(&at);
                        if there && new && !taken && !clash {
                            assert!(merged.contains(word.as_str()), "{word} is lost\n{shown}");
                        }
                    }
                }
            }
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
