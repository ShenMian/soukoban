//! A search state.

use std::hash::{Hash, Hasher};

use crate::{
    FxHashSet,
    map::Map,
    path_finding::{compute_area_anchor, compute_reachable_area},
    point::Point,
    tiles::Tiles,
};

/// A search state.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct State {
    /// Position of the player.
    pub player_position: Point,
    /// Positions of all boxes.
    pub box_positions: FxHashSet<Point>,
}

impl State {
    /// Moves the player to the anchor of its reachable area.
    pub fn canonicalize(&mut self, map: &Map) {
        let is_walkable = |position| {
            map.get(position).is_some_and(|tiles| {
                !tiles.intersects(Tiles::Wall) && !self.box_positions.contains(&position)
            })
        };
        let player_reachable_area = compute_reachable_area(self.player_position, is_walkable);
        if let Some(anchor) = compute_area_anchor(&player_reachable_area) {
            self.player_position = anchor;
        }
    }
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
