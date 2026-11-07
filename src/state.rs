//! A search state.

use std::hash::{Hash, Hasher};

use crate::{FxHashSet, point::Point};

/// A search state.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct State {
    /// Position of the player.
    pub player_position: Point,
    /// Positions of all boxes.
    pub box_positions: FxHashSet<Point>,
}

impl Hash for State {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.player_position.hash(state);
        let mut sorted_boxes: Vec<_> = self.box_positions.iter().collect();
        sorted_boxes.sort_by_key(|position| (position.x, position.y));
        for box_position in sorted_boxes {
            box_position.hash(state);
        }
    }
}
