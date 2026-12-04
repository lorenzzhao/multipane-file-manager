//! Fitting a tab caption into its tab: breaks a path into at most N lines and, if it is still too
//! long, cuts a piece out of the whole text (its middle or its beginning), marked by "…".
//!
//! Pango's own ellipsis only ever works on the last line of a wrapped text and breaks inside
//! words with an added "-", which looks like part of the path. So the lines are broken here, with
//! newlines, and no character is added. A line is broken before a `/` (or `\`) when it can be,
//! so a continuation line starts with the separator of the path.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    Middle,
    Start,
}

const ELLIPSIS: char = '\u{2026}';

fn is_separator(c: char) -> bool {
    c == '/' || c == '\\'
}

/// `chars` in at most `max_lines` lines of at most `width` (as `measure` counts it); None if more
/// lines would be needed.
fn wrap(measure: &dyn Fn(&str) -> i32, chars: &[char], width: i32, max_lines: usize) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    let mut position = 0;
    while position < chars.len() {
        if lines.len() == max_lines {
            return None;
        }
        let rest = &chars[position..];
        let text = |count: usize| rest[..count].iter().collect::<String>();
        if measure(&text(rest.len())) <= width {
            lines.push(text(rest.len()));
            break;
        }
        // The most characters that fit (at least one, or nothing would ever fit).
        let (mut low, mut high) = (1, rest.len() - 1);
        while low < high {
            let middle = (low + high + 1) / 2;
            if measure(&text(middle)) <= width {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        // Rather break before a separator, unless that wastes more than half of the line.
        let end = (low / 2).max(1);
        let count = (end..=low).rev().find(|&i| i < rest.len() && is_separator(rest[i])).unwrap_or(low);
        lines.push(text(count));
        position += count;
    }
    Some(lines)
}

/// The caption to show: `text` broken into at most `lines` lines of at most `width`, with a piece
/// replaced by "…" if it does not fit otherwise. Lines are joined by `\n`.
pub fn fit(measure: &dyn Fn(&str) -> i32, text: &str, width: i32, lines: usize, cut: Cut) -> String {
    let lines = lines.max(1);
    let chars: Vec<char> = text.chars().collect();
    if width <= 0 || chars.len() < 2 {
        return text.to_owned();
    }
    if let Some(wrapped) = wrap(measure, &chars, width, lines) {
        return wrapped.join("\n");
    }
    // `kept` characters of the text remain next to the "…".
    let candidate = |kept: usize| -> Vec<char> {
        let (head, tail) = match cut {
            Cut::Start => (0, kept),
            Cut::Middle => (kept.div_ceil(2), kept / 2),
        };
        let mut result: Vec<char> = chars[..head].to_vec();
        result.push(ELLIPSIS);
        result.extend_from_slice(&chars[chars.len() - tail..]);
        result
    };
    let (mut low, mut high) = (0, chars.len() - 1);
    while low < high {
        let middle = (low + high + 1) / 2;
        if wrap(measure, &candidate(middle), width, lines).is_some() {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    wrap(measure, &candidate(low), width, lines).map_or_else(|| ELLIPSIS.to_string(), |wrapped| wrapped.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten pixels per character.
    fn ten(text: &str) -> i32 {
        text.chars().count() as i32 * 10
    }

    #[test]
    fn a_short_text_stays_as_it_is() {
        assert_eq!(fit(&ten, "/home/me", 200, 1, Cut::Middle), "/home/me");
        assert_eq!(fit(&ten, "/home/me", 200, 3, Cut::Start), "/home/me");
    }

    #[test]
    fn one_line_is_cut_in_the_middle_or_at_the_start() {
        let text = "/home/me/projects/mpfm"; // 22 characters
        let middle = fit(&ten, text, 120, 1, Cut::Middle);
        assert_eq!(middle.chars().count(), 12);
        assert!(middle.starts_with("/home/") && middle.contains('\u{2026}') && middle.ends_with("mpfm"), "{middle}");
        let start = fit(&ten, text, 120, 1, Cut::Start);
        assert_eq!(start.chars().count(), 12);
        assert!(start.starts_with('\u{2026}') && start.ends_with("projects/mpfm") == false && start.ends_with("mpfm"), "{start}");
        assert!(!start.contains('\n') && !middle.contains('\n'));
    }

    #[test]
    fn lines_break_before_a_separator_and_add_no_characters() {
        let text = "/home/me/projects/mpfm";
        let wrapped = fit(&ten, text, 120, 3, Cut::Middle);
        assert_eq!(wrapped.replace('\n', ""), text, "nothing added or removed");
        for line in wrapped.lines() {
            assert!(ten(line) <= 120, "{line}");
        }
        assert!(wrapped.lines().skip(1).all(|l| l.starts_with('/')), "{wrapped}");
        assert!(!wrapped.contains('-'));
    }

    #[test]
    fn too_long_for_the_lines_cuts_the_whole_text_not_the_last_line() {
        let text = "/home/me/projects/mpfm/crates/app-gtk/src";
        let start = fit(&ten, text, 100, 2, Cut::Start);
        assert!(start.starts_with('\u{2026}') && start.ends_with("src") && start.lines().count() <= 2, "{start}");
        assert!(start.lines().all(|l| ten(l) <= 100));
        let middle = fit(&ten, text, 100, 2, Cut::Middle);
        let first = middle.lines().next().unwrap();
        assert!(first.starts_with("/home") && middle.ends_with("src") && middle.contains('\u{2026}'), "{middle}");
        assert!(!middle.lines().last().unwrap().starts_with('\u{2026}') || middle.lines().count() == 1);
    }

    #[test]
    fn a_name_without_separators_breaks_inside() {
        let wrapped = fit(&ten, "abcdefghijklmnopqrstuvwxyz", 100, 3, Cut::Middle);
        assert_eq!(wrapped.replace('\n', ""), "abcdefghijklmnopqrstuvwxyz");
        assert_eq!(wrapped.lines().count(), 3);
    }

    #[test]
    fn a_tiny_width_still_gives_something() {
        assert!(!fit(&ten, "/home/me", 5, 2, Cut::Middle).is_empty());
    }
}
