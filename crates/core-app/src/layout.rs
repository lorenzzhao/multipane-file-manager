//! Geometry and timing rules of the pair rows: sash width, hit tests, double presses and the
//! fitting of the button strip on the sash.

/// Width of the sash between the panes of a pair: it carries the button strip (see `pair_strip`).
pub const PAIR_SASH: i32 = 44;

/// 50:50 position of the sash of a pair that is `width` wide.
pub fn half_position(width: i32) -> i32 {
    ((width - PAIR_SASH) / 2).max(0)
}

/// Share of the space the focused pane gets on a small (phone) screen, where the panes are stacked or
/// side by side without a sash; larger screens keep both panes equal.
pub const PHONE_FOCUS_SHARE: f32 = 0.68;

/// The share of the space (0..1) that the focused pane of a pair gets.
pub fn focused_share(phone: bool) -> f32 {
    if phone { PHONE_FOCUS_SHARE } else { 0.5 }
}

/// True if `pos` lies on the sash between the two children (a few pixels of
/// slack, so it is easy to hit).
pub fn sash_hit(start_end: f64, end_start: f64, pos: f64) -> bool {
    const SLACK: f64 = 3.0;
    pos >= start_end - SLACK && pos <= end_start + SLACK
}

/// A pane of a pair.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Left,
    Right,
}

/// Where a dragged sash goes: its position and the pane that is hidden completely, if any.
///
/// `wanted` is where the pointer puts the sash, `total` the space of both panes together. A pane
/// stops at its smallest width (`min_left`, `min_right`) and disappears once the pointer is past
/// half of it.
pub fn drag_sash(wanted: i32, total: i32, min_left: i32, min_right: i32) -> (i32, Option<Side>) {
    let left = wanted < min_left / 2;
    let right = total - wanted < min_right / 2;
    // In a very narrow row both can be true: the nearer edge wins.
    if left && (!right || wanted <= total / 2) {
        (0, Some(Side::Left))
    } else if right {
        (total.max(0), Some(Side::Right))
    } else {
        (wanted.min(total - min_right).max(min_left), None)
    }
}

/// Two presses this close in time and place count as a double click.
pub fn is_double_press(previous: Option<(std::time::Instant, f64, f64)>, now: std::time::Instant, x: f64, y: f64, max_ms: u64) -> bool {
    previous.is_some_and(|(t, px, py)| {
        now.duration_since(t).as_millis() as u64 <= max_ms && (x - px).abs() <= 8.0 && (y - py).abs() <= 8.0
    })
}

/// Which of the buttons on the sash strip fit into `available` pixels.
///
/// `heights` are the natural heights of the items and `folds` their fold ranks: when not everything
/// fits, items with the lowest rank go first into a "more" button (which takes the height of the
/// tallest item). Returns whether anything is folded and the highest rank that is folded; an
/// item is shown when nothing is folded or its rank is above that limit.
pub fn fit_strip(heights: &[i32], folds: &[u8], spacing: i32, available: i32) -> (bool, u8) {
    let button_height = heights.iter().copied().max().unwrap_or(0);
    let total = |shown: &dyn Fn(usize) -> bool, more: bool| {
        let mut sum = 0;
        let mut count = 0;
        for i in (0..folds.len()).filter(|&i| shown(i)) {
            sum += heights.get(i).copied().unwrap_or(0);
            count += 1;
        }
        if more {
            sum += button_height;
            count += 1;
        }
        sum + spacing * (count - 1).max(0)
    };
    if total(&|_| true, false) <= available {
        return (false, 0);
    }
    // Lines go first, then the buttons, the least used first.
    let mut limit = 1u8;
    while limit < u8::MAX {
        let shown = |i: usize| folds[i] > limit;
        if total(&shown, true) <= available || !folds.iter().any(|&fold| fold > limit) {
            break;
        }
        limit += 1;
    }
    (true, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_press_needs_time_and_place_to_match() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        assert!(is_double_press(Some((t0, 10.0, 10.0)), t0 + Duration::from_millis(200), 12.0, 9.0, 400));
        assert!(!is_double_press(Some((t0, 10.0, 10.0)), t0 + Duration::from_millis(900), 10.0, 10.0, 400));
        assert!(!is_double_press(Some((t0, 10.0, 10.0)), t0 + Duration::from_millis(100), 40.0, 10.0, 400));
        assert!(!is_double_press(None, t0, 0.0, 0.0, 400));
    }

    #[test]
    fn a_pane_is_hidden_past_half_of_its_smallest_width() {
        // 1000 px for both panes, at least 200 (left) and 300 (right).
        assert_eq!(drag_sash(500, 1000, 200, 300), (500, None));
        assert_eq!(drag_sash(150, 1000, 200, 300), (200, None));
        assert_eq!(drag_sash(100, 1000, 200, 300), (200, None));
        assert_eq!(drag_sash(99, 1000, 200, 300), (0, Some(Side::Left)));
        assert_eq!(drag_sash(-50, 1000, 200, 300), (0, Some(Side::Left)));
        assert_eq!(drag_sash(800, 1000, 200, 300), (700, None));
        assert_eq!(drag_sash(851, 1000, 200, 300), (1000, Some(Side::Right)));
        assert_eq!(drag_sash(1200, 1000, 200, 300), (1000, Some(Side::Right)));
        // Too narrow for both: the nearer edge.
        assert_eq!(drag_sash(40, 200, 400, 400), (0, Some(Side::Left)));
        assert_eq!(drag_sash(160, 200, 400, 400), (200, Some(Side::Right)));
    }

    #[test]
    fn sash_hit_has_a_little_slack_but_not_much() {
        // Children end at 100 and start at 106 (a 6 px sash).
        assert!(sash_hit(100.0, 106.0, 103.0));
        assert!(sash_hit(100.0, 106.0, 98.0));
        assert!(sash_hit(100.0, 106.0, 109.0));
        assert!(!sash_hit(100.0, 106.0, 90.0));
        assert!(!sash_hit(100.0, 106.0, 120.0));
    }

    #[test]
    fn a_phone_gives_the_focused_pane_the_bigger_share() {
        assert!(focused_share(true) > 0.5 && focused_share(true) < 1.0);
        assert_eq!(focused_share(false), 0.5);
    }

    #[test]
    fn the_half_position_leaves_room_for_the_sash() {
        assert_eq!(half_position(1000), (1000 - PAIR_SASH) / 2);
        assert_eq!(half_position(10), 0);
    }

    #[test]
    fn everything_stays_when_it_fits() {
        assert_eq!(fit_strip(&[30, 30, 30], &[1, 2, 3], 4, 200), (false, 0));
    }

    #[test]
    fn the_lowest_ranks_fold_first_into_a_more_button() {
        // Three buttons of 30 px with 4 px gaps need 98 px. In 70 px the rank-1 button goes:
        // 2 * 30 + "more" 30 + 2 * 4 = 98 is still too much, so rank 2 goes as well.
        let (folding, limit) = fit_strip(&[30, 30, 30], &[1, 2, 3], 4, 70);
        assert!(folding);
        assert_eq!(limit, 2);
        // Folding one button of four only swaps it for the "more" button, so two go.
        let (_, limit) = fit_strip(&[20, 20, 20, 20], &[1, 2, 3, 4], 4, 90);
        assert_eq!(limit, 2);
    }

    #[test]
    fn a_tiny_space_folds_everything() {
        let (folding, limit) = fit_strip(&[30, 30], &[1, 2], 4, 10);
        assert!(folding);
        assert_eq!(limit, 2);
    }
}
