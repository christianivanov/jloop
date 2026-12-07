//! The dependency graph between the project's classes and the choice of tests to run.
//!
//! Nodes are top-level classes in dotted form (`com.x.Foo`): `com.x.Foo$Bar` is part of
//! `com.x.Foo`. A depends on B when any Utf8 constant of A names B, as `com/x/B`, `Lcom/x/B;` or
//! `com.x.B`. Inheritance counts both ways: when B extends or implements S, S also depends on B,
//! so a test that only knows an interface still reaches the implementation.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fs;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::classfile::{self, ClassInfo};
use crate::state::{Paths, State, Step};

/// Edges: node -> the nodes it depends on.
pub type Graph = BTreeMap<String, BTreeSet<String>>;

/// `com/x/Foo$Bar` -> `com.x.Foo`.
pub fn node(internal: &str) -> String {
    let outer = internal.split('$').next().unwrap_or(internal);
    outer.replace('/', ".")
}

/// Builds the graph from every class of the project, main and test together.
pub fn build(classes: &[ClassInfo]) -> Graph {
    let known: HashSet<&str> = classes.iter().map(|c| c.name.as_str()).collect();
    let mut graph = Graph::new();
    for class in classes {
        let from = node(&class.name);
        let deps = graph.entry(from.clone()).or_default();
        for string in &class.strings {
            for name in references(string, &known) {
                deps.insert(node(name));
            }
        }
        deps.remove(&from);
    }
    // Inheritance, the other way round.
    for class in classes {
        let child = node(&class.name);
        for parent in class.super_name.iter().chain(&class.interfaces) {
            if known.contains(parent.as_str()) {
                let parent = node(parent);
                if parent != child {
                    graph.entry(parent).or_default().insert(child.clone());
                }
            }
        }
    }
    graph
}

/// Project classes named in one Utf8 constant. The constant is cut into words made of
/// identifier characters, `/`, `.` and `$`; each word is tried as is, without a leading `L` (a
/// descriptor) and with dots turned into slashes (a string literal for `Class.forName`).
fn references<'a>(text: &str, known: &HashSet<&'a str>) -> Vec<&'a str> {
    let mut found = Vec::new();
    let words = text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '/' | '.')));
    for word in words.filter(|w| !w.is_empty()) {
        let mut candidates = vec![word.to_string()];
        if let Some(rest) = word.strip_prefix('L') {
            candidates.push(rest.to_string());
        }
        for candidate in candidates {
            let candidate = candidate.trim_matches('.').replace('.', "/");
            if let Some(name) = known.get(candidate.as_str()) {
                found.push(*name);
            }
        }
    }
    found
}

/// Both graphs together, so that a deleted class still leads to the tests that used it.
pub fn union(old: &Graph, new: &Graph) -> Graph {
    let mut merged = new.clone();
    for (from, deps) in old {
        merged
            .entry(from.clone())
            .or_default()
            .extend(deps.iter().cloned());
    }
    merged
}

/// Why a test was chosen. Saved after every run for `jloop why`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reason {
    /// The test reaches a changed class: the path from the test to it.
    Reaches { path: Vec<String> },
    /// It failed in the previous run.
    Pending,
    /// It starts a Spring context and something in src/main changed.
    Spring { changed: String },
    /// `jloop test --all`, the first run, or a state that could not be trusted.
    All { why: String },
    /// Maven ran the tests instead of jloop.
    Maven { why: String },
}

/// For each test reached from a changed class, the path from the test to that class.
pub fn reach(
    graph: &Graph,
    changed: &BTreeSet<String>,
    tests: &BTreeSet<String>,
) -> BTreeMap<String, Vec<String>> {
    let mut reverse: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (from, deps) in graph {
        for to in deps {
            reverse.entry(to.as_str()).or_default().push(from.as_str());
        }
    }
    // Breadth first from the changed classes: `next[n]` is one step closer to a changed class.
    let mut next: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    for start in changed {
        next.insert(start.as_str(), None);
        queue.push_back(start.as_str());
    }
    while let Some(current) = queue.pop_front() {
        for &user in reverse.get(current).map(Vec::as_slice).unwrap_or(&[]) {
            if !next.contains_key(user) {
                next.insert(user, Some(current));
                queue.push_back(user);
            }
        }
    }
    let mut paths = BTreeMap::new();
    for test in tests {
        if !next.contains_key(test.as_str()) {
            continue;
        }
        let mut path = vec![test.clone()];
        let mut at = test.as_str();
        while let Some(Some(step)) = next.get(at) {
            path.push(step.to_string());
            at = step;
        }
        paths.insert(test.clone(), path);
    }
    paths
}

/// Utf8 constants that mean "this class starts a Spring test context".
const SPRING_MARKERS: &[&str] = &[
    "org/springframework/test/context/",
    "org/springframework/boot/test/context/",
    "org/springframework/boot/test/autoconfigure/",
];

pub fn has_spring_marker(class: &ClassInfo) -> bool {
    class.strings.iter().any(|s| {
        let s = s.replace('.', "/");
        SPRING_MARKERS.iter().any(|m| s.contains(m))
    })
}

/// Tests that use the Spring context: directly, through a superclass or through an annotation of
/// their own. Followed through test code only, so a test that merely touches main code that
/// mentions Spring does not count.
pub fn spring_tests(
    graph: &Graph,
    tests: &BTreeSet<String>,
    test_nodes: &BTreeSet<String>,
    marked: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for test in tests {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut queue = vec![test.as_str()];
        while let Some(current) = queue.pop() {
            if !seen.insert(current) {
                continue;
            }
            if marked.contains(current) {
                found.insert(test.clone());
                break;
            }
            for dep in graph.get(current).into_iter().flatten() {
                if test_nodes.contains(dep) {
                    queue.push(dep.as_str());
                }
            }
        }
    }
    found
}

/// Every compiled class of the project, read once: hashes for the change check, contents for
/// the graph.
pub struct Scan {
    /// blake3 by `main/` or `test/` plus the path in the output folder.
    pub hashes: BTreeMap<String, String>,
    pub classes: Vec<ClassInfo>,
    pub main_nodes: BTreeSet<String>,
    pub test_nodes: BTreeSet<String>,
    /// Test-side nodes whose constants mention the Spring test context.
    pub spring_marked: BTreeSet<String>,
    /// A class file the reader did not understand: then every test runs.
    pub unreadable: Option<String>,
}

pub fn scan(paths: &Paths) -> Result<Scan> {
    let mut scan = Scan {
        hashes: BTreeMap::new(),
        classes: Vec::new(),
        main_nodes: BTreeSet::new(),
        test_nodes: BTreeSet::new(),
        spring_marked: BTreeSet::new(),
        unreadable: None,
    };
    for step in [Step::Main, Step::Test] {
        let dir = paths.classes(step);
        if !dir.is_dir() {
            continue;
        }
        for entry in WalkDir::new(&dir).sort_by_file_name() {
            let entry = entry?;
            if !entry.file_type().is_file() || entry.path().extension().is_none_or(|e| e != "class")
            {
                continue;
            }
            let bytes = fs::read(entry.path())
                .with_context(|| format!("cannot read {}", entry.path().display()))?;
            let rel = entry
                .path()
                .strip_prefix(&dir)?
                .to_string_lossy()
                .to_string();
            scan.hashes.insert(
                format!("{}/{rel}", step.name()),
                blake3::hash(&bytes).to_hex().to_string(),
            );
            match classfile::parse(&bytes) {
                Ok(info) => {
                    let n = node(&info.name);
                    if step == Step::Test && has_spring_marker(&info) {
                        scan.spring_marked.insert(n.clone());
                    }
                    match step {
                        Step::Main => scan.main_nodes.insert(n),
                        Step::Test => scan.test_nodes.insert(n),
                    };
                    scan.classes.push(info);
                }
                Err(e) => {
                    scan.unreadable
                        .get_or_insert(format!("cannot read {rel}: {e}"));
                }
            }
        }
    }
    Ok(scan)
}

/// `main/com/x/Foo$1.class` -> `com.x.Foo`.
fn node_of_key(key: &str) -> String {
    let path = key.split_once('/').map_or(key, |(_, rest)| rest);
    node(path.strip_suffix(".class").unwrap_or(path))
}

/// Classes added, deleted or changed since the baseline, as graph nodes.
pub fn changed(
    before: &BTreeMap<String, String>,
    now: &BTreeMap<String, String>,
) -> BTreeSet<String> {
    let mut changed = BTreeSet::new();
    for (key, hash) in now {
        if before.get(key) != Some(hash) {
            changed.insert(node_of_key(key));
        }
    }
    for key in before.keys() {
        if !now.contains_key(key) {
            changed.insert(node_of_key(key));
        }
    }
    changed
}

pub struct Selection {
    /// Test class -> why it runs.
    pub reasons: BTreeMap<String, Reason>,
    pub changed: BTreeSet<String>,
}

/// Chooses the tests: those that reach a changed class through the old and new graphs together,
/// those that failed last time, and the Spring tests when src/main changed. With `all`, every
/// test, for the reason given.
pub fn select(
    scan: &Scan,
    graph: &Graph,
    baseline: Option<&State>,
    tests: &BTreeSet<String>,
    all: Option<&str>,
) -> Selection {
    let every = |why: &str| Selection {
        reasons: tests
            .iter()
            .map(|t| {
                (
                    t.clone(),
                    Reason::All {
                        why: why.to_string(),
                    },
                )
            })
            .collect(),
        changed: BTreeSet::new(),
    };
    if let Some(why) = all {
        return every(why);
    }
    let Some(baseline) = baseline else {
        return every("there is no baseline from a previous run");
    };
    if let Some(problem) = &scan.unreadable {
        return every(problem);
    }
    let changed = changed(&baseline.classes, &scan.hashes);
    let mut reasons: BTreeMap<String, Reason> =
        reach(&union(&baseline.graph, graph), &changed, tests)
            .into_iter()
            .map(|(test, path)| (test, Reason::Reaches { path }))
            .collect();
    for test in baseline.pending.iter().filter(|t| tests.contains(*t)) {
        reasons.entry(test.clone()).or_insert(Reason::Pending);
    }
    let main_change = changed
        .iter()
        .find(|c| scan.main_nodes.contains(*c) || baseline.main_nodes.contains(*c));
    if let Some(main_change) = main_change {
        for test in spring_tests(graph, tests, &scan.test_nodes, &scan.spring_marked) {
            if let std::collections::btree_map::Entry::Vacant(entry) = reasons.entry(test) {
                entry.insert(Reason::Spring {
                    changed: main_change.clone(),
                });
            }
        }
    }
    Selection { reasons, changed }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class(name: &str, super_name: &str, interfaces: &[&str], strings: &[&str]) -> ClassInfo {
        ClassInfo {
            name: name.into(),
            super_name: Some(super_name.into()),
            interfaces: interfaces.iter().map(|s| s.to_string()).collect(),
            strings: strings.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn finds_names_in_every_form() {
        let known: HashSet<&str> = ["a/Money", "a/Loan", "a/Loan$Builder", "a/Plugin"]
            .into_iter()
            .collect();
        let mut found = references(
            "(La/Money;[La/Loan$Builder;)Ljava/util/List<La/Loan;>;",
            &known,
        );
        found.sort();
        assert_eq!(found, ["a/Loan", "a/Loan$Builder", "a/Money"]);
        assert_eq!(references("a.Plugin", &known), ["a/Plugin"]);
        assert_eq!(references("a/Money", &known), ["a/Money"]);
        assert!(references("Money", &known).is_empty());
    }

    #[test]
    fn inner_classes_belong_to_their_outer_class() {
        assert_eq!(node("a/b/Loan$Builder"), "a.b.Loan");
        let graph = build(&[
            class("a/Loan", "java/lang/Object", &[], &["a/Loan$Builder"]),
            class("a/Loan$Builder", "java/lang/Object", &[], &["La/Money;"]),
            class("a/Money", "java/lang/Object", &[], &[]),
        ]);
        assert_eq!(graph["a.Loan"], set(&["a.Money"]));
    }

    #[test]
    fn inheritance_counts_both_ways() {
        let graph = build(&[
            class("a/RateSource", "java/lang/Object", &[], &[]),
            class(
                "a/RateTable",
                "java/lang/Object",
                &["a/RateSource"],
                &["a/RateSource"],
            ),
            class(
                "a/RateSourceTest",
                "java/lang/Object",
                &[],
                &["La/RateSource;"],
            ),
        ]);
        assert!(graph["a.RateSource"].contains("a.RateTable"));
        let paths = reach(&graph, &set(&["a.RateTable"]), &set(&["a.RateSourceTest"]));
        assert_eq!(
            paths["a.RateSourceTest"],
            ["a.RateSourceTest", "a.RateSource", "a.RateTable"]
        );
    }

    #[test]
    fn a_deleted_class_is_found_through_the_old_graph() {
        let old = build(&[
            class("a/Fees", "java/lang/Object", &[], &[]),
            class("a/FeesTest", "java/lang/Object", &[], &["a.Fees"]),
        ]);
        let new = build(&[class("a/FeesTest", "java/lang/Object", &[], &["a.Fees"])]);
        let tests = set(&["a.FeesTest"]);
        assert!(reach(&new, &set(&["a.Fees"]), &tests).is_empty());
        assert_eq!(
            reach(&union(&old, &new), &set(&["a.Fees"]), &tests).len(),
            1
        );
    }

    #[test]
    fn only_tests_that_reach_a_change_are_chosen() {
        let graph = build(&[
            class("a/Money", "java/lang/Object", &[], &[]),
            class("a/Loan", "java/lang/Object", &[], &["La/Money;"]),
            class("a/Rates", "java/lang/Object", &[], &[]),
            class("a/LoanTest", "java/lang/Object", &[], &["La/Loan;"]),
            class("a/RatesTest", "java/lang/Object", &[], &["La/Rates;"]),
        ]);
        let tests = set(&["a.LoanTest", "a.RatesTest"]);
        let paths = reach(&graph, &set(&["a.Money"]), &tests);
        assert_eq!(paths.keys().collect::<Vec<_>>(), ["a.LoanTest"]);
        assert_eq!(paths["a.LoanTest"], ["a.LoanTest", "a.Loan", "a.Money"]);
        // A changed test reaches itself.
        assert_eq!(
            reach(&graph, &set(&["a.RatesTest"]), &tests)["a.RatesTest"],
            ["a.RatesTest"]
        );
    }

    #[test]
    fn finds_spring_tests_through_superclasses_and_annotations() {
        let classes = [
            class(
                "a/Base",
                "java/lang/Object",
                &[],
                &["Lorg/springframework/test/context/junit/jupiter/SpringJUnitConfig;"],
            ),
            class("a/Child", "a/Base", &[], &["a/Base"]),
            class(
                "a/MyContext",
                "java/lang/Object",
                &["java/lang/annotation/Annotation"],
                &["Lorg/springframework/test/context/ContextConfiguration;"],
            ),
            class("a/Annotated", "java/lang/Object", &[], &["La/MyContext;"]),
            class("a/Plain", "java/lang/Object", &[], &["La/Money;"]),
            class("a/Money", "java/lang/Object", &[], &[]),
        ];
        let graph = build(&classes);
        let marked: BTreeSet<String> = classes
            .iter()
            .filter(|c| has_spring_marker(c))
            .map(|c| node(&c.name))
            .collect();
        let test_nodes = set(&["a.Base", "a.Child", "a.MyContext", "a.Annotated", "a.Plain"]);
        let tests = set(&["a.Child", "a.Annotated", "a.Plain"]);
        assert_eq!(
            spring_tests(&graph, &tests, &test_nodes, &marked),
            set(&["a.Annotated", "a.Child"])
        );
    }
}
