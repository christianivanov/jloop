//! Phase 2 on tests/fixtures/spring: tests that use the Spring context run on any change in
//! src/main, whether they use it directly, through a superclass or through a project annotation.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use common::*;

static PROJECT: OnceLock<Mutex<PathBuf>> = OnceLock::new();

fn java(dir: &Path, set: &str, class: &str) -> PathBuf {
    dir.join("src")
        .join(set)
        .join("java/com/example/greetings")
        .join(format!("{class}.java"))
}

/// The Spring tests, plus the abstract base and the annotation: their names match Surefire's
/// patterns, so they are candidates too, even if JUnit finds no tests in them.
const SPRING: &[&str] = &[
    "AbstractSpringTest",
    "AnnotatedSpringTest",
    "GreeterSpringTest",
    "InheritedSpringTest",
    "SpringContextTest",
];

#[test]
fn a_bean_nothing_names_wakes_every_spring_test() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "spring");
    {
        let _audit = edit(
            &java(&dir, "main", "AuditLog"),
            "entries.add(entry);",
            "entries.add(entry.trim());",
        );
        let out = jloop(&dir, &["test"]);
        assert_eq!(out.code, 0);
        assert!(
            out.first_line().starts_with("OK 3 passed (3 of 4 tests, "),
            "{}",
            out.stdout
        );
        assert!(
            out.first_line().ends_with(", incl. 3 Spring tests)"),
            "{}",
            out.stdout
        );
        assert_eq!(last_selected(&dir), names(SPRING));
        let why = jloop(&dir, &["why", "AnnotatedSpringTest"]);
        assert!(why.stdout.contains(
            "it uses the Spring context, which runs on any change in src/main (AuditLog changed)"
        ));
        assert!(
            jloop(&dir, &["why", "TextUtilsTest"])
                .stdout
                .contains("did not run")
        );
    }
    settle(&dir);
}

#[test]
fn any_change_in_main_wakes_the_spring_tests_too() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "spring");
    {
        let _text = edit(
            &java(&dir, "main", "TextUtils"),
            "text.isEmpty()",
            "text.isBlank()",
        );
        let out = jloop(&dir, &["test"]);
        assert_eq!(out.code, 0);
        let mut expected = names(SPRING);
        expected.insert("TextUtilsTest".to_string());
        assert_eq!(last_selected(&dir), expected);
        // GreeterSpringTest reaches TextUtils through the graph anyway; the other two only
        // through the Spring rule.
        assert!(
            out.first_line().ends_with(", incl. 2 Spring tests)"),
            "{}",
            out.stdout
        );
    }
    settle(&dir);
}

#[test]
fn a_change_in_a_test_does_not_wake_the_spring_tests() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "spring");
    {
        let _test = edit(
            &java(&dir, "test", "TextUtilsTest"),
            "capitalizesTheFirstLetter",
            "capitalizesOnlyTheFirstLetter",
        );
        let out = jloop(&dir, &["test"]);
        assert_eq!(out.code, 0);
        assert_eq!(last_selected(&dir), names(&["TextUtilsTest"]));
    }
    settle(&dir);
}
