//! Phase 2 on tests/fixtures/sample: which tests `jloop test` chooses, and when it hands over to
//! Maven. One shared project, initialised once; each test changes it, checks, and puts it back.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use common::*;

static PROJECT: OnceLock<Mutex<PathBuf>> = OnceLock::new();

fn main_java(dir: &Path, class: &str) -> PathBuf {
    dir.join("src/main/java/com/example/loans")
        .join(format!("{class}.java"))
}

fn test_java(dir: &Path, class: &str) -> PathBuf {
    dir.join("src/test/java/com/example/loans")
        .join(format!("{class}.java"))
}

fn class_hashes(dir: &Path) -> BTreeMap<String, String> {
    let text = fs::read_to_string(dir.join(".jloop/state.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    json["classes"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
        .collect()
}

#[test]
fn nothing_changed_runs_nothing() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "sample");
    let out = jloop(&dir, &["test"]);
    assert_eq!(out.code, 0);
    assert_eq!(
        out.stdout,
        "OK 0 affected tests. Nothing was verified beyond compilation.\nlog: .jloop/last.log\n"
    );
}

#[test]
fn a_changed_class_runs_only_the_tests_that_use_it() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "sample");
    {
        // A blank line moves every line number below it: the bytecode changes, the behaviour does not.
        let _money = edit(
            &main_java(&dir, "Money"),
            "public class Money {",
            "public class Money {\n",
        );
        let out = jloop(&dir, &["test"]);
        assert_eq!(out.code, 0);
        assert!(
            out.first_line()
                .starts_with("OK 13 passed, 1 skipped (14 of 18 tests, "),
            "{}",
            out.stdout
        );
        check_format(&out);
        assert_eq!(
            last_selected(&dir),
            names(&["LoanCalculatorTest", "MoneyTest"])
        );

        let why = jloop(&dir, &["why", "LoanCalculatorTest"]);
        assert_eq!(why.code, 0);
        assert!(why.stdout.contains("it reaches a changed class"));
        let not = jloop(&dir, &["why", "RateTableTest"]);
        assert!(not.stdout.contains("did not run in the last `jloop test`"));
        assert!(not.stdout.contains("  changed: Money"));
    }
    settle(&dir);
}

#[test]
fn an_implementation_reaches_the_tests_that_only_know_its_interface() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "sample");
    {
        let _impl = edit(
            &main_java(&dir, "RateTable"),
            "unknown product: ",
            "no such product: ",
        );
        let out = jloop(&dir, &["test"]);
        assert_eq!(out.code, 0);
        assert_eq!(
            last_selected(&dir),
            names(&["RateSourceTest", "RateTableTest"])
        );
        let why = jloop(&dir, &["why", "RateSourceTest"]);
        assert!(
            why.stdout
                .contains("  RateSourceTest -> RateSource -> RateTable (changed)"),
            "{}",
            why.stdout
        );
    }
    settle(&dir);
}

#[test]
fn a_changed_constant_reaches_the_classes_it_was_copied_into() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "sample");
    {
        // javac copies MAX_MONTHS into LoanCalculator: nothing names LoanLimits any more, but
        // LoanCalculator's bytecode changes with it.
        let _limit = edit(
            &main_java(&dir, "LoanLimits"),
            "MAX_MONTHS = 480",
            "MAX_MONTHS = 720",
        );
        let out = jloop(&dir, &["test"]);
        assert_eq!(out.code, 1);
        assert_eq!(last_selected(&dir), names(&["LoanCalculatorTest"]));
        assert!(
            out.stdout
                .contains("LoanCalculatorTest.rejectsLoansLongerThanTheLimit:"),
            "{}",
            out.stdout
        );
        check_format(&out);
    }
    settle(&dir);
}

#[test]
fn a_deleted_class_reaches_the_tests_that_used_it() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "sample");
    {
        // FeesPluginTest loads Fees by name: it still compiles without it, and only the old graph
        // knows that it used it.
        let _fees = delete(&main_java(&dir, "Fees"));
        let out = jloop(&dir, &["test"]);
        assert_eq!(out.code, 1);
        assert_eq!(last_selected(&dir), names(&["FeesPluginTest"]));
        assert!(
            out.stdout
                .contains("  ClassNotFoundException: com.example.loans.Fees"),
            "{}",
            out.stdout
        );
    }
    settle(&dir);
}

#[test]
fn a_changed_inner_class_counts_as_its_outer_class() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "sample");
    let before = class_hashes(&dir);
    {
        let _rates = edit(
            &main_java(&dir, "LoanCalculator"),
            "return annualRatePercent.divide(HUNDRED, MC).divide(MONTHS_PER_YEAR, MC);",
            "return annualRatePercent.divide(BigDecimal.valueOf(1200), MC);",
        );
        let out = jloop(&dir, &["test"]);
        assert_eq!(out.code, 0);
        let after = class_hashes(&dir);
        let changed: Vec<&String> = after
            .keys()
            .filter(|k| before.get(*k) != after.get(*k))
            .collect();
        assert_eq!(
            changed,
            ["main/com/example/loans/LoanCalculator$Rates.class"]
        );
        assert_eq!(last_selected(&dir), names(&["LoanCalculatorTest"]));
    }
    settle(&dir);
}

#[test]
fn a_failed_test_runs_again_until_it_passes() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "sample");
    {
        let _broken = edit(
            &test_java(&dir, "MoneyTest"),
            "assertEquals(\"12.50\"",
            "assertEquals(\"12.60\"",
        );
        let first = jloop(&dir, &["test"]);
        assert_eq!(first.code, 1);
        assert_eq!(last_selected(&dir), names(&["MoneyTest"]));

        // No new changes: it runs again because it failed.
        let again = jloop(&dir, &["test"]);
        assert_eq!(again.code, 1);
        assert_eq!(last_selected(&dir), names(&["MoneyTest"]));
        assert!(
            jloop(&dir, &["why", "MoneyTest"])
                .stdout
                .contains("it failed in the run before")
        );
    }
    // Fixed: it runs once more, passes, and is no longer pending.
    let fixed = jloop(&dir, &["test"]);
    assert_eq!(fixed.code, 0);
    assert_eq!(last_selected(&dir), names(&["MoneyTest"]));
    let quiet = jloop(&dir, &["test"]);
    assert!(quiet.first_line().starts_with("OK 0 affected tests"));
}

#[test]
fn a_changed_resource_goes_to_maven() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "sample");
    {
        let _rates = edit(
            &dir.join("src/main/resources/rates.properties"),
            "mortgage=3.10",
            "mortgage=3.20",
        );
        let out = jloop(&dir, &["test"]);
        assert_eq!(out.code, 1);
        let lines: Vec<&str> = out.stdout.lines().collect();
        assert_eq!(
            lines[0],
            "FALLBACK mvn test: src/main/resources/rates.properties changed"
        );
        assert!(
            lines[1].starts_with("FAIL 16 passed, 1 failed, 1 skipped (18 of 18 tests, "),
            "{}",
            out.stdout
        );
        assert_eq!(lines[2], "RateTableTest.readsRatesFromTheClasspath:15");
        assert_eq!(lines[3], "  expected: <3.10> but was: <3.20>");
        check_format(&out);
    }
    // Back as it was: jloop's own baseline still holds, Maven is not needed.
    let out = jloop(&dir, &["test"]);
    assert_eq!(out.code, 0);
    assert!(out.first_line().starts_with("OK 0 affected tests"));
}

#[test]
fn a_changed_pom_goes_to_maven_and_rebuilds_the_baseline() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "sample");
    {
        let _pom = edit(
            &dir.join("pom.xml"),
            "</properties>",
            "  <note>changed</note>\n  </properties>",
        );
        let out = jloop(&dir, &["test"]);
        assert_eq!(out.code, 0);
        assert_eq!(out.first_line(), "FALLBACK mvn test: pom.xml changed");
        assert!(
            out.stdout
                .lines()
                .nth(1)
                .unwrap()
                .starts_with("OK 17 passed, 1 skipped (18 of 18 tests, ")
        );
        assert!(
            jloop(&dir, &["why", "MoneyTest"])
                .stdout
                .contains("ran under Maven")
        );

        // Maven passed, so jloop learnt the new pom: the next run is its own again.
        let next = jloop(&dir, &["test"]);
        assert_eq!(next.code, 0);
        assert!(next.first_line().starts_with("OK 0 affected tests"));
    }
    // Putting the pom back is another change: Maven once more.
    let back = jloop(&dir, &["test"]);
    assert_eq!(back.code, 0);
    assert_eq!(back.first_line(), "FALLBACK mvn test: pom.xml changed");
}

#[test]
fn a_new_test_class_runs() {
    if !java_available() {
        return;
    }
    let dir = shared_project(&PROJECT, "sample");
    {
        let _new = create(
            &test_java(&dir, "LoanLimitsTest"),
            "package com.example.loans;\n\nclass LoanLimitsTest {\n    @org.junit.jupiter.api.Test\n    void fortyYears() {\n        org.junit.jupiter.api.Assertions.assertEquals(480, LoanLimits.MAX_MONTHS);\n    }\n}\n",
        );
        let out = jloop(&dir, &["test"]);
        assert_eq!(out.code, 0);
        assert!(
            out.first_line().starts_with("OK 1 passed (1 of 19 tests, "),
            "{}",
            out.stdout
        );
        assert_eq!(last_selected(&dir), names(&["LoanLimitsTest"]));
    }
    settle(&dir);
}
