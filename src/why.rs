//! `jloop why <Test>`: why a test class ran, or did not, in the last `jloop test`.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Result, bail};

use crate::graph::Reason;
use crate::run::simple_name;
use crate::state::{self, LastRun, Paths};
use crate::{NAME, exit, report};

const MAX_CHANGED: usize = 10;

pub fn run(root: &Path, name: &str) -> Result<u8> {
    let paths = Paths::new(root);
    if !paths.config().exists() {
        bail!("this project is not set up: run `{NAME} init` first");
    }
    let Some(last) = state::load_last_run(&paths) else {
        bail!("no `{NAME} test` has finished yet");
    };
    let mut known: BTreeSet<String> = last.reasons.keys().cloned().collect();
    if let Some(state) = state::load_state(&paths) {
        known.extend(state.test_counts.keys().cloned());
    }
    let test = find(&known, name)?;
    report::print(&explain(&test, &last));
    Ok(exit::OK)
}

/// A fully qualified name, a simple name or a trailing part of the name.
fn find(known: &BTreeSet<String>, name: &str) -> Result<String> {
    let name = name
        .trim()
        .trim_end_matches(".java")
        .trim_end_matches(".class");
    if known.contains(name) {
        return Ok(name.to_string());
    }
    let matches: Vec<&String> = known
        .iter()
        .filter(|t| t.ends_with(&format!(".{name}")))
        .collect();
    match matches.as_slice() {
        [one] => Ok((*one).clone()),
        [] => bail!("no test class named {name} ran or was known in the last `{NAME} test`"),
        many => {
            let list: Vec<&str> = many.iter().take(MAX_CHANGED).map(|s| s.as_str()).collect();
            bail!("{name} is ambiguous: {}", list.join(", "))
        }
    }
}

pub fn explain(test: &str, last: &LastRun) -> Vec<String> {
    let ran = |why: &str| format!("{test} ran in the last `{NAME} test`: {why}");
    match last.reasons.get(test) {
        Some(Reason::Reaches { path }) => {
            let steps: Vec<&str> = path.iter().map(|p| simple_name(p)).collect();
            vec![
                ran("it reaches a changed class"),
                format!("  {} (changed)", steps.join(" -> ")),
            ]
        }
        Some(Reason::Pending) => vec![ran(
            "it failed in the run before, so it runs until it passes",
        )],
        Some(Reason::Spring { changed }) => vec![ran(&format!(
            "it uses the Spring context, which runs on any change in src/main ({} changed)",
            simple_name(changed)
        ))],
        Some(Reason::All { why }) => vec![ran(why)],
        Some(Reason::Maven { why }) => vec![format!(
            "{test} ran under Maven in the last `{NAME} test`: {why}"
        )],
        None if last.fallback.is_some() => {
            vec![format!(
                "{test} did not run: Maven ran the tests in the last `{NAME} test` and did not report it"
            )]
        }
        None => {
            let mut lines = vec![format!(
                "{test} did not run in the last `{NAME} test`: it does not reach any changed class"
            )];
            if last.changed.is_empty() {
                lines.push("  nothing changed".to_string());
            } else {
                let names: Vec<&str> = last
                    .changed
                    .iter()
                    .take(MAX_CHANGED)
                    .map(|c| simple_name(c))
                    .collect();
                let more = last.changed.len().saturating_sub(MAX_CHANGED);
                let tail = if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                };
                lines.push(format!("  changed: {}{tail}", names.join(", ")));
            }
            lines
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn last(reasons: &[(&str, Reason)], changed: &[&str]) -> LastRun {
        LastRun {
            changed: changed.iter().map(|s| s.to_string()).collect(),
            reasons: reasons
                .iter()
                .map(|(t, r)| (t.to_string(), r.clone()))
                .collect(),
            fallback: None,
        }
    }

    #[test]
    fn explains_a_path_to_a_changed_class() {
        let path = vec![
            "a.LoanCalculatorTest".to_string(),
            "a.LoanCalculator".to_string(),
            "a.Money".to_string(),
        ];
        let run = last(
            &[("a.LoanCalculatorTest", Reason::Reaches { path })],
            &["a.Money"],
        );
        assert_eq!(
            explain("a.LoanCalculatorTest", &run),
            [
                "a.LoanCalculatorTest ran in the last `jloop test`: it reaches a changed class",
                "  LoanCalculatorTest -> LoanCalculator -> Money (changed)",
            ]
        );
        assert_eq!(
            explain("a.RateTableTest", &run),
            [
                "a.RateTableTest did not run in the last `jloop test`: it does not reach any changed class",
                "  changed: Money",
            ]
        );
    }

    #[test]
    fn finds_tests_by_simple_name() {
        let known: BTreeSet<String> = ["a.MoneyTest", "b.MoneyTest", "a.RateTableTest"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(find(&known, "RateTableTest").unwrap(), "a.RateTableTest");
        assert_eq!(find(&known, "a.MoneyTest").unwrap(), "a.MoneyTest");
        assert!(find(&known, "MoneyTest").is_err());
        assert!(find(&known, "Nope").is_err());
    }
}
