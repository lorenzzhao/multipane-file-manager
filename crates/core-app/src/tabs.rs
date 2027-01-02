//! Tab bookkeeping of a pane: the stack of recently closed tabs and the tab-count rules.

/// How many closed tabs a pane remembers.
pub const CLOSED_TABS_KEPT: usize = 20;

/// What is needed to bring back a closed tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedTab<D> {
    pub dir: D,
    /// Position the tab had in the pane.
    pub index: usize,
    pub sort: String,
    pub thumbs: bool,
    pub preview: bool,
}

/// Recently closed tabs, newest last.
#[derive(Debug)]
pub struct ClosedTabs<D> {
    stack: Vec<ClosedTab<D>>,
}

impl<D> Default for ClosedTabs<D> {
    fn default() -> Self {
        ClosedTabs { stack: Vec::new() }
    }
}

impl<D> ClosedTabs<D> {
    pub fn push(&mut self, tab: ClosedTab<D>) {
        self.stack.push(tab);
        if self.stack.len() > CLOSED_TABS_KEPT {
            self.stack.remove(0);
        }
    }

    /// The most recently closed tab.
    pub fn pop(&mut self) -> Option<ClosedTab<D>> {
        self.stack.pop()
    }

    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }
}

/// Whether tab `index` of `count` tabs may be closed: the last remaining tab never is.
pub fn can_close_tab(count: usize, index: usize) -> bool {
    count > 1 && index < count
}

/// Whether a pane with `count` tabs has room for one more.
pub fn can_add_tab(count: usize, max: usize) -> bool {
    count < max
}

/// Whether tab `index` of a pane with `from` tabs may move to a pane with `to` tabs: a pane is
/// never left without a tab.
pub fn can_move_tab(from: usize, index: usize, to: usize, max: usize) -> bool {
    can_close_tab(from, index) && can_add_tab(to, max)
}

/// The tab reached by moving `step` tabs from `current`, wrapping around. `count` must be > 0.
pub fn cycle_index(current: usize, step: isize, count: usize) -> usize {
    (current as isize + step).rem_euclid(count as isize) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(i: usize) -> ClosedTab<usize> {
        ClosedTab { dir: i, index: i, sort: "name".into(), thumbs: false, preview: false }
    }

    #[test]
    fn the_newest_closed_tab_comes_back_first_and_old_ones_are_dropped() {
        let mut closed = ClosedTabs::default();
        assert!(closed.is_empty());
        for i in 0..CLOSED_TABS_KEPT + 5 {
            closed.push(tab(i));
        }
        assert_eq!(closed.pop().unwrap().dir, CLOSED_TABS_KEPT + 4);
        let mut count = 1;
        while closed.pop().is_some() {
            count += 1;
        }
        assert_eq!(count, CLOSED_TABS_KEPT);
    }

    #[test]
    fn the_last_tab_is_never_closed() {
        assert!(!can_close_tab(1, 0));
        assert!(can_close_tab(2, 1));
        assert!(!can_close_tab(2, 2));
    }

    #[test]
    fn only_a_tab_that_leaves_others_behind_can_move_to_a_pane_with_room() {
        assert!(can_move_tab(2, 0, 1, 16));
        assert!(!can_move_tab(1, 0, 1, 16));
        assert!(!can_move_tab(2, 2, 1, 16));
        assert!(can_move_tab(2, 1, 15, 16));
        assert!(!can_move_tab(2, 1, 16, 16));
    }

    #[test]
    fn cycling_wraps_around_in_both_directions() {
        assert_eq!(cycle_index(2, 1, 3), 0);
        assert_eq!(cycle_index(0, -1, 3), 2);
        assert_eq!(cycle_index(1, 1, 3), 2);
    }
}
