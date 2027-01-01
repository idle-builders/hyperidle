//! One three-way merge of two edits of the same sequence: a document's blocks in the editor,
//! the lines of an agent's file in the runner. Both must decide the same.

/// Which side's element a piece takes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum From {
    Mine,
    Theirs,
}

/// One element of the merged sequence and where it stands in each of the three.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Piece {
    pub base: Option<usize>,
    pub mine: Option<usize>,
    pub theirs: Option<usize>,
    /// Both sides changed it, each in its own way; mine is taken.
    pub both: bool,
    pub from: From,
}

/// Past this many differences the stretch between the first and last one counts as replaced.
const FAR: usize = 4000;
/// Past this many pairs a replaced stretch is paired by position alone.
const PAIRS: usize = 250_000;

/// A change one side made is taken, changes of different elements both stay, and one both made
/// counts once. An element both changed is mine; one that was deleted by one and changed by the
/// other stays, changed. What both put in at one place stays, theirs first.
///
/// `alike` says which new element is the changed form of which old one: `None` never, `Some(0)`
/// only when it stands exactly in its place, more the likelier. `within` says that an element's
/// words stand in another's: when their change of an element loses to mine, what they joined into
/// it stays and what they split off it goes.
pub fn merge<T: PartialEq>(
    base: &[T],
    mine: &[T],
    theirs: &[T],
    alike: impl Fn(&T, &T) -> Option<usize>,
    within: impl Fn(&T, &T) -> bool,
) -> Vec<Piece> {
    let m = changes(base, mine, &alike);
    let t = changes(base, theirs, &alike);
    let mut out = Vec::with_capacity(mine.len().max(theirs.len()));
    // Their last element before here, when it lost to mine: its place in the base and in theirs.
    let mut lost: Option<(usize, usize)> = None;
    for i in 0..=base.len() {
        let split = |b: usize| lost.is_some_and(|(was, _)| within(&theirs[b], &base[was]));
        let put: Vec<usize> = t.put[i].iter().copied().filter(|&b| !split(b)).collect();
        inserted(&mut out, mine, theirs, &m.put[i], &put);
        if i == base.len() {
            break;
        }
        let (a, b) = (m.to[i], t.to[i]);
        let mine_changed = a.is_none_or(|a| mine[a] != base[i]);
        let theirs_changed = b.is_none_or(|b| theirs[b] != base[i]);
        let joined =
            b.is_none() && !mine_changed && lost.is_some_and(|(_, t)| within(&base[i], &theirs[t]));
        let from = match (a, b) {
            (Some(_), None) if joined => From::Mine,
            (None, None) => continue,
            (Some(_), None) if mine_changed => From::Mine,
            (None, Some(_)) if theirs_changed => From::Theirs,
            (None, _) | (_, None) => continue,
            _ if !mine_changed && theirs_changed => From::Theirs,
            _ => From::Mine,
        };
        let both = matches!((a, b), (Some(a), Some(b))
            if mine_changed && theirs_changed && mine[a] != theirs[b]);
        if let Some(b) = b {
            lost = both.then_some((i, b));
        }
        out.push(Piece {
            base: Some(i),
            mine: a,
            theirs: b,
            both,
            from,
        });
    }
    out
}

/// What both put in before one element of the base.
fn inserted<T: PartialEq>(
    out: &mut Vec<Piece>,
    mine: &[T],
    theirs: &[T],
    put_mine: &[usize],
    put_theirs: &[usize],
) {
    let piece = |mine, theirs, from| Piece {
        base: None,
        mine,
        theirs,
        both: false,
        from,
    };
    let mut done = 0;
    for &a in put_mine {
        // The same element on both sides counts once.
        match put_theirs[done..]
            .iter()
            .position(|&b| theirs[b] == mine[a])
        {
            Some(at) => {
                for &b in &put_theirs[done..done + at] {
                    out.push(piece(None, Some(b), From::Theirs));
                }
                out.push(piece(Some(a), Some(put_theirs[done + at]), From::Mine));
                done += at + 1;
            }
            None => {
                // Theirs come first.
                for &b in &put_theirs[done..] {
                    if !put_mine.iter().any(|&a| mine[a] == theirs[b]) {
                        out.push(piece(None, Some(b), From::Theirs));
                        done += 1;
                    } else {
                        break;
                    }
                }
                out.push(piece(Some(a), None, From::Mine));
            }
        }
    }
    for &b in &put_theirs[done..] {
        out.push(piece(None, Some(b), From::Theirs));
    }
}

struct Changes {
    /// What each element of the base became.
    to: Vec<Option<usize>>,
    /// What is new before each element of the base, and at its end.
    put: Vec<Vec<usize>>,
}

fn changes<T: PartialEq>(
    base: &[T],
    side: &[T],
    alike: &impl Fn(&T, &T) -> Option<usize>,
) -> Changes {
    let mut out = Changes {
        to: vec![None; base.len()],
        put: vec![Vec::new(); base.len() + 1],
    };
    let (mut i, mut j) = (0, 0);
    for (a, b) in same(base, side)
        .into_iter()
        .chain([(base.len(), side.len())])
    {
        let mut next = (i, j);
        for (x, y) in pairs(&base[i..a], &side[j..b], alike) {
            let (x, y) = (i + x, j + y);
            // New elements stand as early as they can, so that both sides agree on where.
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

/// The longest run of equal elements in order (Myers).
fn same<T: PartialEq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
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

/// Which elements of a replaced stretch are the changed form of which.
fn pairs<T>(a: &[T], b: &[T], alike: &impl Fn(&T, &T) -> Option<usize>) -> Vec<(usize, usize)> {
    let (n, m) = (a.len(), b.len());
    if n == 0 || m == 0 {
        return Vec::new();
    }
    let in_place = |from: (usize, usize), to: (usize, usize), out: &mut Vec<(usize, usize)>| {
        if to.0 - from.0 == to.1 - from.1 {
            out.extend(
                (from.0..to.0)
                    .zip(from.1..to.1)
                    .filter(|&(i, j)| alike(&a[i], &b[j]).is_some()),
            );
        }
    };
    let mut anchors = Vec::new();
    if n * m <= PAIRS && (n > 1 || m > 1) {
        // The order-keeping choice of pairs that are the most alike.
        let mut best = vec![0; (n + 1) * (m + 1)];
        let at = |i: usize, j: usize| i * (m + 1) + j;
        let mut score = vec![0; n * m];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                let s = alike(&a[i], &b[j]).unwrap_or(0);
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
                anchors.push((i, j));
                (i, j) = (i + 1, j + 1);
            } else if best[at(i, j)] == best[at(i + 1, j)] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    let mut out = Vec::new();
    let mut from = (0, 0);
    for &(i, j) in &anchors {
        in_place(from, (i, j), &mut out);
        out.push((i, j));
        from = (i + 1, j + 1);
    }
    in_place(from, (n, m), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words that begin the same are forms of one another; `_` is an empty line.
    fn alike(a: &&str, b: &&str) -> Option<usize> {
        let same = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
        (*a != "_").then_some(same)
    }

    fn merged(base: &str, mine: &str, theirs: &str) -> String {
        let words = |s: &'static str| s.split_whitespace().collect::<Vec<_>>();
        let [b, m, t] = [base, mine, theirs].map(|s| words(s.to_owned().leak()));
        let within = |part: &&str, whole: &&str| *part != "_" && whole.contains(part);
        let pieces = merge(&b, &m, &t, alike, within);
        let word = |p: &Piece| match p.from {
            From::Mine => m[p.mine.unwrap()],
            From::Theirs => t[p.theirs.unwrap()],
        };
        pieces.iter().map(word).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn each_sides_changes_stay_and_mine_wins_a_clash() {
        for (base, mine, theirs, result) in [
            // One side only.
            ("a b c", "a b c", "a B c", "a B c"),
            ("a b c", "a c", "a b c", "a c"),
            ("a b c", "a b c", "a b x c", "a b x c"),
            // Elements right beside each other.
            ("a b c", "a1 b c", "a b1 c", "a1 b1 c"),
            ("a b", "a1 b", "a b1", "a1 b1"),
            // The same change counts once, and a clash is mine.
            ("a b", "a b1", "a b1", "a b1"),
            ("a b", "a b x", "a b x", "a b x"),
            ("a b", "a b1", "a b2", "a b1"),
            // They joined two, or split one, that I changed: nothing of mine goes, nothing doubles.
            ("ab cd", "ab1 cd", "abcd", "ab1 cd"),
            ("abcd e", "abcd1 e", "ab cd e", "abcd1 e"),
            // Deleted by one, changed by the other.
            ("a b c", "a c", "a b1 c", "a b1 c"),
            ("a b c", "a b1 c", "a c", "a b1 c"),
            ("a b c", "a c", "a c", "a c"),
            // Both put something at one place.
            ("a b", "a m b", "a t b", "a t m b"),
            ("a", "a x y", "a x z", "a x z y"),
            // Their new element before the one they changed does not cost it.
            ("a b", "a b1", "a new b2", "a new b1"),
            ("a b", "a b1", "a b2 new", "a b1 new"),
            // A rewrite in place is a change; an empty line is nobody's.
            ("a b c", "a x c", "a y c", "a x c"),
            ("a _", "a x", "a y", "a y x"),
            ("", "x", "y", "y x"),
            ("a b c", "a b c", "", ""),
        ] {
            assert_eq!(
                merged(base, mine, theirs),
                result,
                "{base:?} {mine:?} {theirs:?}"
            );
        }
    }

    #[test]
    fn a_long_document_keeps_far_apart_changes() {
        let base: Vec<String> = (0..5000).map(|i| format!("line {i}")).collect();
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        mine[10] = "line mine".into();
        mine.insert(4000, "put".into());
        theirs[4990] = "line theirs".into();
        theirs.remove(20);
        let pieces = merge(&base, &mine, &theirs, |_, _| Some(0), |_, _| false);
        let text: Vec<&str> = pieces
            .iter()
            .map(|p| match p.from {
                From::Mine => mine[p.mine.unwrap()].as_str(),
                From::Theirs => theirs[p.theirs.unwrap()].as_str(),
            })
            .collect();
        let mut expected = mine.clone();
        expected[4991] = "line theirs".into();
        expected.remove(20);
        assert_eq!(text, expected);
    }
}
