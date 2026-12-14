//! Read-only ENG-03 bridge. One process checks a prefix of one disposable
//! profile's observations. A new boot of the worker must preserve the bindings.
use std::io::{self, Read};

type Row = [i32; 5];
type Snapshot = Vec<Row>;

// Each row is [window, tab, active, pinned, group]. Order comes from the
// checked native indices. Slot names here are Rust fixture identities only.
fn validate(history: &[Snapshot]) -> Option<usize> {
    let count = history.len();
    if !(1..=11).contains(&count) {
        return None;
    }
    let [left, a, ..] = *history[0].first()?;
    if left < 0 || a < 0 || history[0] != [[left, a, 1, 0, -1]] {
        return None;
    }
    if count == 1 {
        return Some(1);
    }
    let b = history[1].get(1)?[1];
    if b < 0 || b == a {
        return None;
    }
    let group = if count >= 5 {
        history[4].first()?[4]
    } else {
        0
    };
    if group < 0 {
        return None;
    }
    let first = [left, a, 1, 0, -1];
    let copy = [left, b, 0, 0, -1];
    let expected = [
        [first, copy],
        [[left, b, 1, 0, -1], [left, a, 0, 0, -1]],
        [copy, first],
        [[left, b, 0, 0, group], [left, a, 1, 0, group]],
    ];
    if history[1..].iter().zip(expected).any(|(x, y)| *x != y) {
        return None;
    }
    if count < 6 {
        return Some(count);
    }
    let [right, anchor, ..] = *history[5].get(2)?;
    if right < 0 || right == left || anchor < 0 || [a, b].contains(&anchor) {
        return None;
    }
    let moved = [first, [right, anchor, 0, 1, -1], [right, b, 1, 0, -1]];
    let retired = [first, [right, anchor, 1, 1, -1]];
    if history[5] != [copy, first, [right, anchor, 1, 1, -1]]
        || (count >= 7 && history[6] != moved)
        || (count >= 8 && history[7] != moved)
        || (count >= 9 && history[8] != retired)
    {
        return None;
    }
    if count < 10 {
        return Some(count);
    }
    let d = history[9].get(2)?[1];
    let replacement = [first, [right, anchor, 0, 1, -1], [right, d, 1, 0, -1]];
    (d >= 0 && ![a, b, anchor].contains(&d) && history[9..].iter().all(|rows| *rows == replacement))
        .then_some(count)
}

fn parse(input: &str) -> Option<usize> {
    let history = input
        .lines()
        .map(|line| {
            let fields: Vec<_> = line
                .split_ascii_whitespace()
                .map(str::parse::<i32>)
                .collect::<Result<_, _>>()
                .ok()?;
            if !matches!(fields.len(), 5 | 10 | 15) {
                return None;
            }
            fields
                .chunks_exact(5)
                .map(|row| row.try_into().ok())
                .collect()
        })
        .collect::<Option<Vec<_>>>()?;
    validate(&history)
}

fn main() -> io::Result<()> {
    let mut input = String::new();
    io::stdin().take(2049).read_to_string(&mut input)?;
    if let Some(count) = parse(&input).filter(|_| input.len() <= 2048) {
        println!("{count}");
        Ok(())
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_rebinding_after_restart_and_stale_close() {
        let a = [5, 1, 1, 0, -1];
        let b = [5, 2, 0, 0, -1];
        let moved = vec![a, [7, 3, 0, 1, -1], [7, 2, 1, 0, -1]];
        let history = vec![
            vec![a],
            vec![a, b],
            vec![[5, 2, 1, 0, -1], [5, 1, 0, 0, -1]],
            vec![b, a],
            vec![[5, 2, 0, 0, 1], [5, 1, 1, 0, 1]],
            vec![b, a, [7, 3, 1, 1, -1]],
            moved.clone(),
            moved,
            vec![a, [7, 3, 1, 1, -1]],
            vec![a, [7, 3, 0, 1, -1], [7, 4, 1, 0, -1]],
            vec![a, [7, 3, 0, 1, -1], [7, 4, 1, 0, -1]],
        ];
        for i in 1..=11 {
            assert_eq!(validate(&history[..i]), Some(i));
        }
        for (i, j, k, v) in [
            (1, 1, 1, 1),
            (2, 0, 2, 0),
            (4, 0, 4, 9),
            (5, 2, 0, 5),
            (6, 1, 3, 0),
            (7, 2, 1, 99),
            (8, 1, 1, 2),
            (9, 2, 1, 2),
            (10, 2, 1, 5),
        ] {
            let mut bad = history.clone();
            bad[i][j][k] = v;
            assert_eq!(validate(&bad), None);
        }
    }

    #[test]
    fn rejects_bad_wire_format() {
        assert_eq!(parse("7 13 1 0 -1\n"), Some(1));
        for input in [
            "",
            "\n",
            "99",
            "7 13 1 0 -1 5",
            "7 13 1 0 secret",
            "-1 13 1 0 -1",
        ] {
            assert_eq!(parse(input), None);
        }
    }
}
