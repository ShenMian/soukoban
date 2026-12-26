//! A grid-based map.

use std::{
    collections::VecDeque,
    fmt,
    hash::{Hash, Hasher},
    ops::{Index, IndexMut},
    str::FromStr,
};

use rustc_hash::{FxBuildHasher, FxHasher};

use crate::{
    Actions, FxHashMap, FxHashSet, Level, action::Action, deadlock::*, direction::Direction,
    error::ParseMapError, path_finding::*, point::Point, run_length::rle_decode, state::State,
    tiles::Tiles,
};

/// A grid-based map.
///
/// Map is used to store the map data of the Sokoban level.
#[derive(Clone, Eq, Debug)]
pub struct Map {
    data: Vec<Tiles>,
    dimensions: Point,

    state: State,
    goal_positions: FxHashSet<Point>,
}

impl Map {
    /// Creates a new `Map` from actions.
    ///
    /// Tries to restore the map with a complete solution. This method can only
    /// restore the parts of the map that are used by the solution.
    ///
    /// # Errors
    ///
    /// Returns an error if the actions don't result in a valid map.
    pub fn with_actions(actions: &Actions) -> Result<Self, ParseMapError> {
        let (dimensions, player_position) = compute_dimensions_and_player_position(actions);

        let mut instance = Self::with_dimensions(dimensions);

        let mut initial_box_positions = FxHashSet::default();
        let mut current_box_positions = FxHashSet::default();
        let mut current_player_position = player_position;
        for action in actions.iter() {
            instance[current_player_position] = Tiles::Floor;
            current_player_position += action.direction().into();
            if action.is_shift() {
                instance[current_player_position + action.direction().into()] = Tiles::Floor;
                // The player pushed the box when moving, which means there is a
                // box at the player's current position
                if !current_box_positions.contains(&current_player_position) {
                    current_box_positions.insert(current_player_position);
                    initial_box_positions.insert(current_player_position);
                }
                current_box_positions.remove(&current_player_position);
                current_box_positions.insert(current_player_position + action.direction().into());
            }
        }
        instance[current_player_position] = Tiles::Floor;

        // The current positions of the boxes are their final positions, which
        // are the target positions
        let box_positions = initial_box_positions;
        let goal_positions = current_box_positions;
        if box_positions.is_empty() {
            return Err(ParseMapError::MissingBoxOrGoal);
        }
        if box_positions.contains(&player_position) {
            return Err(ParseMapError::InvalidActions);
        }

        instance[player_position].insert(Tiles::Player);
        for box_position in &box_positions {
            instance[*box_position].insert(Tiles::Box);
        }
        for goal_position in &goal_positions {
            instance[*goal_position].insert(Tiles::Goal);
        }
        instance.add_walls_around_floors();

        instance.state.player_position = player_position;
        instance.state.box_positions = box_positions;
        instance.goal_positions = goal_positions;

        // Verify the solution
        let mut level = Level::from_map(instance.clone());
        let directions = actions.iter().map(Action::direction);
        level
            .execute_batch(directions)
            .map_err(|_| ParseMapError::InvalidActions)?;
        if !level.map().is_solved() {
            return Err(ParseMapError::InvalidActions);
        }

        Ok(instance)
    }

    /// Creates a new, empty `Map` with the specified dimensions.
    ///
    /// Warning: This will create an invalid map. Some associated functions will
    /// not work properly until the map becomes valid.
    #[allow(clippy::cast_sign_loss)]
    #[must_use]
    pub(crate) fn with_dimensions(dimensions: Point) -> Self {
        debug_assert!(dimensions.x >= 0 && dimensions.y >= 0);
        Self {
            data: vec![Tiles::empty(); (dimensions.x * dimensions.y) as usize],
            dimensions,
            state: State {
                player_position: Point::ZERO,
                box_positions: FxHashSet::default(),
            },
            goal_positions: FxHashSet::default(),
        }
    }

    /// Returns the dimensions of the map.
    #[must_use]
    pub fn dimensions(&self) -> Point {
        self.dimensions
    }

    /// Returns the position of the player.
    #[must_use]
    pub fn player_position(&self) -> Point {
        self.state.player_position
    }

    /// Sets the position of the player.
    pub fn set_player_position(&mut self, position: Point) {
        self.index_mut(self.state.player_position)
            .remove(Tiles::Player);
        self[position].insert(Tiles::Player);
        self.state.player_position = position;
    }

    /// Returns a reference to the positions of the boxes.
    #[must_use]
    pub fn box_positions(&self) -> &FxHashSet<Point> {
        &self.state.box_positions
    }

    /// Returns a reference to the positions of the goals.
    #[must_use]
    pub fn goal_positions(&self) -> &FxHashSet<Point> {
        &self.goal_positions
    }

    /// Sets a box position from one to another.
    ///
    /// # Panics
    ///
    /// Panics if there is no box at the `from` position or there is already a
    /// box at the `to` position.
    pub fn set_box_position(&mut self, from: Point, to: Point) {
        self.remove_box_position(from);
        self.add_box_position(to);
    }

    /// Returns `true` if the map is solved.
    #[must_use]
    pub fn is_solved(&self) -> bool {
        self.state.box_positions == self.goal_positions
    }

    /// Canonicalizes the map.
    ///
    /// Remove elements from the map that are not relevant to the solution. This
    /// guarantees that the move‑optimal solution does not change.
    ///
    /// This method simplifies the map in linear time and can be used for map
    /// deduplication.
    ///
    /// # Time complexity
    ///
    /// Typically `O(N)` where `N` is the number of cells in the map. In the
    /// worst case this may degrade to `O(N²)`.
    pub fn canonicalize(&mut self) {
        self.set_frozen_boxes_to_walls();
        self.set_useless_floors_to_walls();
        self.remove_unreachable_walls();
        self.remove_unreachable_boxes();
        self.shrink_to_fit();
        self.canonicalize_transform();
    }

    /// Shrinks the dimensions of the map by trims the empty area around the
    /// map.
    pub fn shrink_to_fit(&mut self) {
        let mut new_dimensions = self.dimensions;
        let mut offset = Point::new(0, 0);

        // Trim top empty rows and bottom empty rows
        let is_row_empty = |y| {
            let mut row = (0..self.dimensions.x).map(|x| self[Point::new(x, y)]);
            row.all(|tiles| tiles.is_empty())
        };
        for y in 0..self.dimensions.y {
            if is_row_empty(y) {
                offset.y += 1;
                new_dimensions.y -= 1;
            } else {
                break;
            }
        }
        debug_assert_ne!(new_dimensions.y, 0);
        for y in (0..self.dimensions.y).rev() {
            if is_row_empty(y) {
                new_dimensions.y -= 1;
            } else {
                break;
            }
        }

        // Trim left empty columns and right empty columns
        let is_column_empty = |x| {
            let mut column = (0..self.dimensions.y).map(|y| self[Point::new(x, y)]);
            column.all(|tiles| tiles.is_empty())
        };
        for x in 0..self.dimensions.x {
            if is_column_empty(x) {
                offset.x += 1;
                new_dimensions.x -= 1;
            } else {
                break;
            }
        }
        for x in (0..self.dimensions.x).rev() {
            if is_column_empty(x) {
                new_dimensions.x -= 1;
            } else {
                break;
            }
        }

        self.truncate(offset, new_dimensions);
    }

    /// Truncates the map to the provided dimensions and copies tiles from the
    /// original map start at the specified offset to the new map.
    pub fn truncate(&mut self, offset: Point, dimensions: Point) {
        debug_assert!(offset.x + dimensions.x <= self.dimensions.x);
        debug_assert!(offset.y + dimensions.y <= self.dimensions.y);
        debug_assert!(
            offset.x >= 0 && offset.y >= 0,
            "offset must be non-negative"
        );
        debug_assert!(
            dimensions.x >= 0 && dimensions.y >= 0,
            "dimensions must be non-negative"
        );

        let mut clamped_map = Self::with_dimensions(dimensions);
        for y in 0..dimensions.y {
            for x in 0..dimensions.x {
                let position = Point::new(x, y);
                clamped_map[position] = self[position + offset];
            }
        }
        self.data = clamped_map.data;
        self.dimensions = clamped_map.dimensions;

        self.state.player_position -= offset;
        self.state.box_positions = self
            .state
            .box_positions
            .iter()
            .copied()
            .map(|position| position - offset)
            .collect();
        self.goal_positions = self
            .goal_positions
            .iter()
            .copied()
            .map(|position| position - offset)
            .collect();
    }

    /// Returns tiles at the specified position or `None` if out of bounds.
    #[must_use]
    pub fn get(&self, position: Point) -> Option<&Tiles> {
        if self.in_bounds(position) {
            Some(unsafe { self.get_unchecked(position) })
        } else {
            None
        }
    }

    /// Returns a mutable reference to tiles at the specified position or `None`
    /// if out of bounds.
    #[must_use]
    pub fn get_mut(&mut self, position: Point) -> Option<&mut Tiles> {
        if self.in_bounds(position) {
            Some(unsafe { self.get_unchecked_mut(position) })
        } else {
            None
        }
    }

    /// Returns tiles at the specified position, without doing bounds checking.
    ///
    /// For a safe alternative see [`get`].
    ///
    /// # Safety
    ///
    /// Calling this method with an out-of-bounds position is *[undefined
    /// behavior]* even if the resulting reference is not used.
    ///
    /// [`get`]: Map::get
    /// [undefined behavior]: https://doc.rust-lang.org/reference/behavior-considered-undefined.html
    #[allow(clippy::cast_sign_loss)]
    #[must_use]
    pub unsafe fn get_unchecked(&self, position: Point) -> &Tiles {
        debug_assert!(self.in_bounds(position));
        unsafe {
            self.data
                .get_unchecked((position.y * self.dimensions.x + position.x) as usize)
        }
    }

    /// Returns a mutable reference to tiles at the specified position, without
    /// doing bounds checking.
    ///
    /// For a safe alternative see [`get_mut`].
    ///
    /// # Safety
    ///
    /// Calling this method with an out-of-bounds position is *[undefined
    /// behavior]* even if the resulting reference is not used.
    ///
    /// [`get_mut`]: Map::get_mut
    /// [undefined behavior]: https://doc.rust-lang.org/reference/behavior-considered-undefined.html
    #[allow(clippy::cast_sign_loss)]
    #[must_use]
    pub unsafe fn get_unchecked_mut(&mut self, position: Point) -> &mut Tiles {
        debug_assert!(self.in_bounds(position));
        unsafe {
            self.data
                .get_unchecked_mut((position.y * self.dimensions.x + position.x) as usize)
        }
    }

    /// Checks if a position is within the bounds of the map.
    #[must_use]
    pub fn in_bounds(&self, position: Point) -> bool {
        0 <= position.x
            && position.x < self.dimensions.x
            && 0 <= position.y
            && position.y < self.dimensions.y
    }

    /// Checks if a position is traversable.
    #[must_use]
    pub fn is_walkable(&self, position: Point) -> bool {
        self.in_bounds(position) && !self[position].intersects(Tiles::Wall | Tiles::Box)
    }

    /// Rotates the map 90° clockwise.
    pub fn rotate_cw(&mut self) {
        let dimensions = self.dimensions;
        let rotate_position =
            |position: Point| Point::new(dimensions.y - 1 - position.y, position.x);
        self.transform(rotate_position, self.dimensions.yx());
    }

    /// Rotates the map 90° counter-clockwise.
    pub fn rotate_ccw(&mut self) {
        let dimensions = self.dimensions;
        let rotate_position =
            |position: Point| Point::new(position.y, dimensions.x - 1 - position.x);
        self.transform(rotate_position, self.dimensions.yx());
    }

    /// Flips the map horizontally.
    pub fn flip_horizontal(&mut self) {
        let dimensions = self.dimensions;
        let flip_position = |position: Point| Point::new(dimensions.x - 1 - position.x, position.y);
        self.transform(flip_position, self.dimensions);
    }

    /// Flips the map vertically.
    pub fn flip_vertical(&mut self) {
        let dimensions = self.dimensions;
        let flip_position = |position: Point| Point::new(position.x, dimensions.y - 1 - position.y);
        self.transform(flip_position, self.dimensions);
    }

    /// Adds a box at the given position.
    ///
    /// # Panics
    ///
    /// Panics if there is already a box at the given position.
    fn add_box_position(&mut self, position: Point) {
        self[position].insert(Tiles::Box);
        let inserted = self.state.box_positions.insert(position);
        assert!(inserted, "box position already exists");
    }

    /// Removes a box at the given position.
    ///
    /// # Panics
    ///
    /// Panics if there is no box at the given position.
    fn remove_box_position(&mut self, position: Point) {
        self[position].remove(Tiles::Box);
        let removed = self.state.box_positions.remove(&position);
        assert!(removed, "box position does not exist");
    }

    /// Removes a goal at the given position.
    ///
    /// # Panics
    ///
    /// Panics if the position does not contain a goal.
    fn remove_goal_position(&mut self, position: Point) {
        self[position].remove(Tiles::Goal);
        let removed = self.goal_positions.remove(&position);
        assert!(removed, "goal position does not exist");
    }

    /// Sets useless floors to walls.
    fn set_useless_floors_to_walls(&mut self) {
        for useless_floor in compute_useless_floors(self.clone()) {
            self[useless_floor].remove(Tiles::Floor);
            self[useless_floor].insert(Tiles::Wall);
        }
    }

    /// Sets frozen boxes on goals to walls.
    ///
    /// A box can only be removed together with the goal beneath it to keep
    /// the number of boxes and goals equal.
    fn set_frozen_boxes_to_walls(&mut self) {
        let positions: Vec<_> = compute_frozen_boxes(self)
            .intersection(&self.goal_positions)
            .copied()
            .collect();

        for position in positions {
            self.remove_goal_position(position);
            self.remove_box_position(position);
            self[position].remove(Tiles::Floor);
            self[position].insert(Tiles::Wall);
        }
    }

    /// Removes unreachable walls.
    fn remove_unreachable_walls(&mut self) {
        self.data
            .iter_mut()
            .for_each(|tiles| tiles.remove(Tiles::Wall));
        self.add_walls_around_floors();
    }

    /// Removes unreachable boxes and goals.
    fn remove_unreachable_boxes(&mut self) {
        for position in self
            .state
            .box_positions
            .iter()
            .filter(|position| !self[**position].intersects(Tiles::Floor))
            .copied()
            .collect::<Vec<_>>()
        {
            debug_assert!(
                self[position].contains(Tiles::Box | Tiles::Goal),
                "map has no solution"
            );
            self.remove_goal_position(position);
            self.remove_box_position(position);
        }
    }

    /// Canonicalizes the transformation of the map.
    ///
    /// Applies all 8 transformations of the dihedral group D₄ and keeps the one
    /// with the smallest hash. This guarantees that symmetric maps obtain the
    /// same representation.
    fn canonicalize_transform(&mut self) {
        let mut transformed_maps = FxHashMap::with_capacity_and_hasher(8, FxBuildHasher);
        let mut min_hash = u64::MAX;
        for i in 0..8 {
            if i == 4 {
                self.flip_horizontal();
            }
            self.rotate_cw();
            self.canonicalize_player();

            let mut hasher = FxHasher::default();
            self.hash(&mut hasher);
            let hash = hasher.finish();

            transformed_maps.insert(hash, self.clone());
            min_hash = min_hash.min(hash);
        }
        *self = transformed_maps.remove(&min_hash).unwrap();
    }

    /// Canonicalizes the player position within the reachable area.
    ///
    /// Moves the player to the anchor (top‑leftmost cell) of the reachable
    /// area. This guarantees that the player's location is described
    /// identically whenever the same area is reachable.
    fn canonicalize_player(&mut self) {
        let player_reachable_area =
            compute_reachable_area(self.state.player_position, |position| {
                self.is_walkable(position)
            });
        self.set_player_position(compute_area_anchor(&player_reachable_area).unwrap());
    }

    /// Transforms the map based on the provided operation and new dimensions.
    fn transform<F>(&mut self, f: F, new_dimensions: Point)
    where
        F: Fn(Point) -> Point + Copy,
    {
        let mut transformed_map = Self::with_dimensions(new_dimensions);
        for x in 0..self.dimensions.x {
            for y in 0..self.dimensions.y {
                let position = Point::new(x, y);
                transformed_map[f(position)] = self[position];
            }
        }
        self.data = transformed_map.data;
        self.dimensions = transformed_map.dimensions;
        self.state.player_position = f(self.state.player_position);
        self.state.box_positions = self.state.box_positions.iter().copied().map(f).collect();
        self.goal_positions = self.goal_positions.iter().copied().map(f).collect();
    }

    fn add_walls_around_floors(&mut self) {
        for x in 1..self.dimensions.x - 1 {
            for y in 1..self.dimensions.y - 1 {
                let position = Point::new(x, y);
                if self[position].intersects(Tiles::Floor) {
                    const OFFSETS: [Point; 8] = [
                        Point::new(1, 0),
                        Point::new(-1, 0),
                        Point::new(0, 1),
                        Point::new(0, -1),
                        Point::new(1, 1),
                        Point::new(-1, -1),
                        Point::new(1, -1),
                        Point::new(-1, 1),
                    ];
                    for offset in OFFSETS {
                        let neighbor = position + offset;
                        if !self[neighbor].intersects(Tiles::Floor) {
                            self[neighbor].insert(Tiles::Wall);
                        }
                    }
                }
            }
        }
    }

    /// Performs a flood fill algorithm starting from the specified position,
    /// updating the tiles with the value provided within the area surrounded by
    /// the provided border.
    fn flood_fill(&mut self, position: Point, value: Tiles, border: Tiles) {
        let mut deque = VecDeque::new();
        deque.push_back(position);
        while let Some(position) = deque.pop_front() {
            if !self.in_bounds(position) || self[position].intersects(value | border) {
                continue;
            }
            self[position].insert(value);
            for direction in Direction::iter() {
                let neighbor = position + direction.into();
                deque.push_back(neighbor);
            }
        }
    }
}

impl FromStr for Map {
    type Err = ParseMapError;

    /// Creates a new `Map` from XSB format string.
    ///
    /// `Map` assumes that the map has a complete exterior wall and a solution.
    /// Some invalid maps will return [`Err`] when created.
    /// Returning [`Ok`] does not mean the map is fully valid, as it is
    /// difficult or even impossible to verify that the map is fully valid.
    fn from_str(xsb: &str) -> Result<Self, Self::Err> {
        // Calculate map dimensions and indentation
        let mut indent = usize::MAX;
        let mut dimensions = Point::ZERO;
        let mut buf = String::with_capacity(xsb.len());
        for line in xsb.split(['\n', '|']) {
            let mut line = line.trim_end().to_string();
            if line.is_empty() {
                continue;
            }
            // If the `line` contains digits, perform RLE decoding
            if line.chars().any(char::is_numeric) {
                line = rle_decode(&line)?;
            }
            dimensions.x = dimensions.x.max(line.len() as i32);
            dimensions.y += 1;
            indent = indent.min(line.chars().take_while(char::is_ascii_whitespace).count());
            buf += &(line + "\n");
        }
        dimensions.x -= indent as i32;

        let mut instance = Self::with_dimensions(dimensions);

        // Parse map data
        let mut player_position = None;
        for (y, line) in buf.lines().enumerate() {
            // Trim map indentation
            let line = &line[indent..];
            for (x, (idx, ch)) in line.char_indices().enumerate() {
                let position = Point::new(x as i32, y as i32);
                instance[position] = match ch {
                    ' ' | '-' | '_' => Tiles::empty(),
                    '#' => Tiles::Wall,
                    '$' => {
                        instance.state.box_positions.insert(position);
                        Tiles::Box
                    }
                    '.' => {
                        instance.goal_positions.insert(position);
                        Tiles::Goal
                    }
                    '@' => {
                        if player_position.is_some() {
                            return Err(ParseMapError::MultiplePlayers(position));
                        }
                        player_position = Some(position);
                        Tiles::Player
                    }
                    '*' => {
                        instance.state.box_positions.insert(position);
                        instance.goal_positions.insert(position);
                        Tiles::Box | Tiles::Goal
                    }
                    '+' => {
                        if player_position.is_some() {
                            return Err(ParseMapError::MultiplePlayers(position));
                        }
                        player_position = Some(position);
                        instance.goal_positions.insert(position);
                        Tiles::Player | Tiles::Goal
                    }
                    _ => {
                        let offset =
                            buf.lines().take(y).map(|l| l.len() + 1).sum::<usize>() + indent + idx;
                        return Err(ParseMapError::InvalidCharacter {
                            ch,
                            offset,
                            src: buf.clone(),
                        });
                    }
                };
            }
        }
        let box_count = instance.state.box_positions.len();
        let goal_count = instance.goal_positions.len();
        if box_count != goal_count {
            return Err(ParseMapError::BoxGoalMismatch {
                box_count,
                goal_count,
            });
        }
        if box_count == 0 {
            return Err(ParseMapError::MissingBoxOrGoal);
        }
        instance.state.player_position = player_position.ok_or(ParseMapError::MissingPlayer)?;

        instance.flood_fill(instance.state.player_position, Tiles::Floor, Tiles::Wall);

        Ok(instance)
    }
}

impl Index<Point> for Map {
    type Output = Tiles;

    fn index(&self, position: Point) -> &Tiles {
        self.get(position).expect("index out of bounds")
    }
}

impl IndexMut<Point> for Map {
    fn index_mut(&mut self, position: Point) -> &mut Tiles {
        self.get_mut(position).expect("index out of bounds")
    }
}

impl PartialEq for Map {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data && self.dimensions == other.dimensions
    }
}

impl Hash for Map {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.data.hash(state);
        self.dimensions.hash(state);
    }
}

impl fmt::Display for Map {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for y in 0..self.dimensions.y {
            for x in 0..self.dimensions.x {
                write!(f, "{}", self[Point::new(x, y)])?;
            }
            writeln!(f)?;
        }
        Ok(())
    }
}

impl From<Map> for State {
    fn from(map: Map) -> Self {
        map.state
    }
}

#[must_use]
fn compute_dimensions_and_player_position(actions: &Actions) -> (Point, Point) {
    let mut min_position = Point::ZERO;
    let mut max_position = Point::ZERO;

    // Calculate the dimensions of the player's and pushed box's movement range
    let mut player_position = Point::ZERO;
    for action in &**actions {
        player_position += action.direction().into();
        if action.is_shift() {
            let box_position = player_position + action.direction().into();
            min_position = min_position.zip_map(&box_position, std::cmp::min);
            max_position = max_position.zip_map(&box_position, std::cmp::max);
        } else {
            min_position = min_position.zip_map(&player_position, std::cmp::min);
            max_position = max_position.zip_map(&player_position, std::cmp::max);
        }
    }

    // Reserve space for walls
    min_position -= Point::new(1, 1);
    max_position += Point::new(1, 1);

    if min_position.x < 0 {
        player_position.x = min_position.x.abs();
    }
    if min_position.y < 0 {
        player_position.y = min_position.y.abs();
    }

    let dimensions = min_position.abs() + max_position.abs() + Point::new(1, 1);

    (dimensions, player_position)
}
