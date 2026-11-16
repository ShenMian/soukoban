//! Pre-computed data and configuration for search algorithms.

use std::{
    collections::VecDeque,
    hash::{Hash, Hasher},
};

use rustc_hash::FxHasher;

use crate::{
    FxHashMap, FxHashSet, Map, State, Tiles,
    bcc_graph::BccGraph,
    direction::{DirectedPosition, Direction},
    path_finding::{compute_area_anchor, compute_reachable_area},
    point::Point,
};

use super::Strategy;

/// Pre-computed data and configuration shared across search algorithms.
///
/// This holds the map, strategy, and lazily-computed lookup tables needed
/// during search. By separating this from `Solver`, search algorithms and
/// `Node` can reference the context without a circular dependency on the
/// solver itself.
#[derive(Clone, Debug)]
pub struct Context {
    /// The map to solve.
    map: Map,
    /// The search strategy to use.
    strategy: Strategy,
    /// Minimum cost to push a box from a position to the nearest goal.
    min_costs: FxHashMap<Point, i32>,
    /// Set of tunnel positions and directions.
    tunnels: FxHashSet<DirectedPosition>,
}

impl Context {
    /// Creates a new `Context`, eagerly computing lower bounds and
    /// tunnels.
    #[must_use]
    pub fn new(map: Map, strategy: Strategy) -> Self {
        Self {
            min_costs: Self::compute_minimum_push(&map),
            tunnels: Self::compute_tunnels(&map),
            map,
            strategy,
        }
    }

    /// Returns a reference to the map.
    #[must_use]
    pub fn map(&self) -> &Map {
        &self.map
    }

    /// Returns the strategy.
    #[must_use]
    pub fn strategy(&self) -> Strategy {
        self.strategy
    }

    /// Returns a reference to the set of minimum costs.
    #[must_use]
    pub fn min_costs(&self) -> &FxHashMap<Point, i32> {
        &self.min_costs
    }

    /// Returns a reference to the set of tunnels.
    #[must_use]
    pub fn tunnels(&self) -> &FxHashSet<DirectedPosition> {
        &self.tunnels
    }

    /// Returns `true` if `position` is a dead position.
    ///
    /// Pushing a box onto a dead position inevitably leads to an unsolvable
    /// state.
    #[must_use]
    pub fn is_dead_position(&self, position: Point) -> bool {
        !self.min_costs.contains_key(&position)
    }

    /// Returns the lower bound on the minimum remaining cost of `state`.
    pub(crate) fn lower_bound(&self, state: &State) -> i32 {
        state
            .box_positions
            .iter()
            .map(|position| self.min_costs[position])
            .sum()
    }

    /// Returns `true` if `state` is deadlocked.
    pub(crate) fn is_deadlocked(&self, state: &State) -> bool {
        state
            .box_positions
            .iter()
            .any(|position| self.is_dead_position(*position))
    }

    /// Returns the hash of `state` used to identify equivalent search nodes.
    ///
    /// The player's exact position is ignored under [`Strategy::Quick`] and
    /// [`Strategy::PushOptimal`], where moving the player is free.
    pub(crate) fn hash(&self, state: &State) -> u64 {
        match self.strategy {
            Strategy::Quick | Strategy::PushOptimal => self.canonicalized_hash(state),
            Strategy::MoveOptimal => hash_state(state),
        }
    }

    /// Returns the hash of `state` after moving the player to the anchor of
    /// its reachable area.
    fn canonicalized_hash(&self, state: &State) -> u64 {
        let mut canonicalized_state = state.clone();
        let player_reachable_area =
            compute_reachable_area(canonicalized_state.player_position, |position| {
                !(self.map[position].intersects(Tiles::Wall)
                    || canonicalized_state.box_positions.contains(&position))
            });
        canonicalized_state.player_position = compute_area_anchor(&player_reachable_area).unwrap();
        hash_state(&canonicalized_state)
    }

    /// Computes and returns the minimum number of pushes to push the box to
    /// the nearest goal.
    pub(crate) fn compute_minimum_push(map: &Map) -> FxHashMap<Point, i32> {
        let mut min_costs = FxHashMap::default();
        let mut costs = FxHashMap::default();
        let mut queue = VecDeque::new();

        // Ignore other boxes
        let is_walkable = |position| !map[position].intersects(Tiles::Wall);
        let bcc = BccGraph::new(map.player_position(), is_walkable);

        for goal_position in map.goal_positions() {
            for pull_direction in Direction::iter() {
                let new_box_position = *goal_position + pull_direction.into();
                let new_player_position = new_box_position + pull_direction.into();

                if is_walkable(new_box_position) && is_walkable(new_player_position) {
                    let state = DirectedPosition::new(new_box_position, pull_direction);
                    costs.insert(state, 1);
                    queue.push_back((state, 1));
                    min_costs.insert(new_box_position, 1);
                }
            }
        }

        for goal in map.goal_positions() {
            min_costs.insert(*goal, 0);
        }

        while let Some((state, cost)) = queue.pop_front() {
            let box_position = state.position;
            let player_position = state.position + state.direction.into();

            for pull_direction in Direction::iter() {
                let new_box_position = box_position + pull_direction.into();
                let new_player_position = new_box_position + pull_direction.into();

                // Check if the player can pull the box
                if !is_walkable(new_box_position) || !is_walkable(new_player_position) {
                    continue;
                }
                if !bcc.is_reachable(player_position, new_box_position, box_position) {
                    continue;
                }

                let new_state = DirectedPosition::new(new_box_position, pull_direction);
                let new_cost = cost + 1;

                let current_cost = costs.entry(new_state).or_insert(i32::MAX);
                if new_cost < *current_cost {
                    *current_cost = new_cost;
                    queue.push_back((new_state, new_cost));

                    let current_min = min_costs.entry(new_box_position).or_insert(i32::MAX);
                    if new_cost < *current_min {
                        *current_min = new_cost;
                    }
                }
            }
        }

        min_costs
    }

    /// Computes and returns the set of tunnels.
    ///
    /// Tunnel is a common type of no influence push.
    /// Since tunnels are only determined by the map terrain, they can be
    /// pre-calculated.
    fn compute_tunnels(map: &Map) -> FxHashSet<DirectedPosition> {
        use itertools::Itertools;

        let mut tunnels = FxHashSet::default();
        for x in 1..map.dimensions().x - 1 {
            for y in 1..map.dimensions().y - 1 {
                let box_position = Point::new(x, y);
                if !map[box_position].intersects(Tiles::Floor) {
                    continue;
                }

                for (up, right, down, left) in [
                    Direction::Up,
                    Direction::Right,
                    Direction::Down,
                    Direction::Left,
                ]
                .into_iter()
                .circular_tuple_windows()
                {
                    let push_direction = up;
                    let (up, right, down, left) =
                        (up.into(), right.into(), down.into(), left.into());

                    let player_position = box_position + down;

                    // Tunnel template matching patterns:
                    //  .      .      .
                    // #$# or #$_ or _$#
                    // #@#    #@#    #@#
                    if map[player_position + left].intersects(Tiles::Wall)
                        && map[player_position + right].intersects(Tiles::Wall)
                        && (map[box_position + left].intersects(Tiles::Wall)
                            && map[box_position + right].intersects(Tiles::Wall)
                            || map[box_position + left].intersects(Tiles::Wall)
                                && map[box_position + right].intersects(Tiles::Floor)
                            || map[box_position + left].intersects(Tiles::Floor)
                                && map[box_position + right].intersects(Tiles::Wall))
                        && map[player_position].intersects(Tiles::Floor)
                        && map[box_position + up].intersects(Tiles::Floor)
                        && !map[box_position].intersects(Tiles::Goal)
                    {
                        tunnels.insert(DirectedPosition::new(box_position, push_direction));
                    }
                }
            }
        }
        tunnels
    }
}

/// Returns the hash of `state`.
fn hash_state(state: &State) -> u64 {
    let mut hasher = FxHasher::default();
    state.hash(&mut hasher);
    hasher.finish()
}
