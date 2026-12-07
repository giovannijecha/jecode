use crate::tui::{
    line::Line,
    text,
    theme::{BODY, MUTED, STRONG, Style},
};

/// The comparison uses the common words in order, ignoring only trailing
/// punctuation. A broad rewrite is clearer without any marks.
pub(super) fn comparison(current: &str, proposed: &str) -> (Line, Line) {
    let (current, proposed) = (text::clean(current), text::clean(proposed));
    let (left, right) = (words(&current), words(&proposed));
    let marks = unchanged(&current, &left, &proposed, &right);
    match marks {
        Some((keep_left, keep_right)) => (
            marked(&current, &left, &keep_left, MUTED, MUTED.strike()),
            marked(&proposed, &right, &keep_right, BODY, STRONG.bold()),
        ),
        None => (Line::new(&current, MUTED), Line::new(&proposed, BODY)),
    }
}

/// Byte ranges leave the spaces and hard line breaks in the original text.
fn words(text: &str) -> Vec<(usize, usize)> {
    let mut at = 0;
    text.split_whitespace()
        .map(|word| {
            let start = at + text[at..].find(word).unwrap();
            at = start + word.len();
            (start, at)
        })
        .collect()
}

fn unchanged(
    a: &str,
    x: &[(usize, usize)],
    b: &str,
    y: &[(usize, usize)],
) -> Option<(Vec<bool>, Vec<bool>)> {
    let (n, m) = (x.len(), y.len());
    // Bound the work on a burst of one-letter words. Only the decoration is optional.
    let cells = (n + 1).saturating_mul(m + 1);
    if n == 0 || m == 0 || cells > 1_000_000 {
        return None;
    }
    let folded = |word: &str| word.trim_end_matches(['.', ',', ';', ':', '!', '?']).len();
    let x: Vec<_> = x
        .iter()
        .map(|&(from, to)| &a[from..from + folded(&a[from..to])])
        .collect();
    let y: Vec<_> = y
        .iter()
        .map(|&(from, to)| &b[from..from + folded(&b[from..to])])
        .collect();
    let equal = |i: usize, j: usize| x[i] == y[j];
    let index = |i, j| i * (m + 1) + j;
    let mut lengths = vec![0_u16; cells];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lengths[index(i, j)] = if equal(i, j) {
                1 + lengths[index(i + 1, j + 1)]
            } else {
                lengths[index(i + 1, j)].max(lengths[index(i, j + 1)])
            };
        }
    }
    if usize::from(lengths[0]) * 5 < n.max(m) * 2 {
        return None;
    }
    let (mut left, mut right) = (vec![false; n], vec![false; m]);
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if equal(i, j) {
            left[i] = true;
            right[j] = true;
            i += 1;
            j += 1;
        } else if lengths[index(i + 1, j)] >= lengths[index(i, j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    Some((left, right))
}

fn marked(text: &str, words: &[(usize, usize)], kept: &[bool], base: Style, change: Style) -> Line {
    let mut line = Line::default();
    let mut at = 0;
    for (&(start, end), &kept) in words.iter().zip(kept) {
        line.push(&text[at..start], base);
        line.push(&text[start..end], if kept { base } else { change });
        at = end;
    }
    line.push(&text[at..], base);
    line
}
