//! One three-way merge of two edits of a Markdown text, by lines. The editor and the runner,
//! for an agent's file, must decide the same.

use std::borrow::Cow;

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

/// Two forms of one table row, cell by cell.
fn cells(base: &str, mine: &str, theirs: &str) -> Option<String> {
    let split = |row: &str| {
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
        (row.ends_with('|') && out.len() > 2).then_some(out)
    };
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
            // Two lines rewritten into one place, neither like the old one: both stay.
            ("a/old/c", "a/xx/c", "a/yy/c", "a/yy/xx/c"),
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
