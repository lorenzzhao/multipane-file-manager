//! Back/Forward history of one tab: the places it has shown and the position in that list.

/// Most places kept; the oldest one is dropped beyond this.
pub const HISTORY_KEPT: usize = 200;

#[derive(Clone, Debug)]
pub struct History<T> {
    items: Vec<T>,
    pos: usize,
}

impl<T: Clone + PartialEq> History<T> {
    pub fn new(start: T) -> Self {
        History { items: vec![start], pos: 0 }
    }

    /// Adds a newly visited place after the current one (forward places are dropped). The same
    /// place twice in a row is not added.
    pub fn record(&mut self, place: T) {
        self.items.truncate(self.pos + 1);
        if self.items.last() != Some(&place) {
            self.items.push(place);
            if self.items.len() > HISTORY_KEPT {
                self.items.remove(0);
            }
        }
        self.pos = self.items.len() - 1;
    }

    pub fn can_go_back(&self) -> bool {
        self.pos > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.pos + 1 < self.items.len()
    }

    /// Moves back (-1) or forward (+1) and returns the place now current; `None` (and no move)
    /// when there is nothing in that direction.
    pub fn step(&mut self, step: isize) -> Option<T> {
        let target = usize::try_from(self.pos as isize + step).ok()?;
        let place = self.items.get(target)?.clone();
        self.pos = target;
        Some(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_and_forward_walk_the_list() {
        let mut h = History::new("a");
        h.record("b");
        h.record("c");
        assert!(h.can_go_back() && !h.can_go_forward());
        assert_eq!(h.step(-1), Some("b"));
        assert_eq!(h.step(-1), Some("a"));
        assert_eq!(h.step(-1), None);
        assert!(!h.can_go_back() && h.can_go_forward());
        assert_eq!(h.step(1), Some("b"));
    }

    #[test]
    fn a_new_place_drops_the_forward_places_and_repeats_are_ignored() {
        let mut h = History::new(1);
        h.record(2);
        h.record(3);
        h.step(-1);
        h.record(4);
        assert!(!h.can_go_forward());
        assert_eq!(h.step(-1), Some(2));
        h.record(2);
        assert!(!h.can_go_forward());
        assert_eq!(h.step(-1), Some(1));
    }

    #[test]
    fn the_oldest_place_is_dropped_beyond_the_limit() {
        let mut h = History::new(0);
        for i in 1..=HISTORY_KEPT + 10 {
            h.record(i);
        }
        let mut steps = 0;
        while h.step(-1).is_some() {
            steps += 1;
        }
        assert_eq!(steps, HISTORY_KEPT - 1);
    }
}
