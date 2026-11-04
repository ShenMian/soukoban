use soukoban::solver::*;

mod utils;
use utils::*;

#[derive(Default)]
struct Counter {
    expanded: u64,
    generated: u64,
}

impl Observer for Counter {
    fn on_node_expanded(&mut self, _node: &Node) {
        self.expanded += 1;
    }

    fn on_successor(&mut self, _parent: &Node, _child: &Node) {
        self.generated += 1;
    }
}

#[derive(Default)]
struct BestHeuristic {
    best: Option<i32>,
}

impl Observer for BestHeuristic {
    fn on_node_expanded(&mut self, node: &Node) {
        let h = node.heuristic();
        if self.best.is_none_or(|best| h < best) {
            self.best = Some(h);
        }
    }
}

#[derive(Default, Debug, Eq, PartialEq)]
struct EventLog {
    started: u64,
    root_heuristic: i32,
    expanded: u64,
    generated: u64,
}

impl Observer for EventLog {
    fn on_search_start(&mut self, root: &Node) {
        self.started += 1;
        self.root_heuristic = root.heuristic();
    }

    fn on_node_expanded(&mut self, _node: &Node) {
        self.expanded += 1;
    }

    fn on_successor(&mut self, _parent: &Node, _child: &Node) {
        self.generated += 1;
    }
}

#[test]
fn noop_observer_matches_plain_search() {
    let level = load_level_from_file("assets/BoxWorld_100.xsb", 1);
    let solver = Solver::new(level.map().clone(), Strategy::Quick);
    let plain = solver.search(Algorithm::AStar).unwrap();
    let mut noop = ();
    let observed = solver
        .search_with_observer(Algorithm::AStar, &mut noop)
        .unwrap();
    assert_eq!(plain, observed);
}

#[test]
fn expansion_hook_counts_nodes() {
    let level = load_level_from_file("assets/BoxWorld_100.xsb", 1);
    let solver = Solver::new(level.map().clone(), Strategy::Quick);
    let mut counter = Counter::default();
    let solution = solver
        .search_with_observer(Algorithm::AStar, &mut counter)
        .unwrap();
    assert!(!solution.is_empty());
    assert!(counter.expanded > 0);
    assert!(counter.generated >= counter.expanded);
}

#[test]
fn observers_compose_via_tuple() {
    let level = load_level_from_file("assets/BoxWorld_100.xsb", 1);
    let solver = Solver::new(level.map().clone(), Strategy::Quick);
    let mut combined = (BestHeuristic::default(), Counter::default());
    solver
        .search_with_observer(Algorithm::AStar, &mut combined)
        .unwrap();
    assert!(combined.0.best.is_some());
    assert!(combined.1.expanded > 0);
}

#[test]
fn observer_by_mut_reference_forwards() {
    let level = load_level_from_file("assets/BoxWorld_100.xsb", 1);
    let solver = Solver::new(level.map().clone(), Strategy::Quick);
    let mut direct = EventLog::default();
    solver
        .search_with_observer(Algorithm::AStar, &mut direct)
        .unwrap();

    let mut forwarded = EventLog::default();
    let mut observer = &mut forwarded;
    solver
        .search_with_observer(Algorithm::AStar, &mut observer)
        .unwrap();

    assert_eq!(forwarded, direct);
    assert_eq!(direct.started, 1);
    assert!(direct.expanded > 0);
    assert!(direct.generated >= direct.expanded);
}

#[test]
fn observer_trait_object_forwards() {
    let level = load_level_from_file("assets/BoxWorld_100.xsb", 1);
    let solver = Solver::new(level.map().clone(), Strategy::Quick);
    let mut direct = EventLog::default();
    solver
        .search_with_observer(Algorithm::AStar, &mut direct)
        .unwrap();

    let mut forwarded = EventLog::default();
    let mut observer: &mut dyn Observer = &mut forwarded;
    solver
        .search_with_observer(Algorithm::AStar, &mut observer)
        .unwrap();

    assert_eq!(forwarded, direct);
}
