//! `jloop test`: compile without Maven, run the affected tests, print the short report. Hands
//! over to Maven when jloop cannot be trusted to give the same answer.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use anyhow::{Result, bail};

use crate::graph::{self, Reason};
use crate::jdk::{self, Jdk};
use crate::report::{self, Counts};
use crate::run::{self, RunResult, Status, TestResult};
use crate::state::{self, Config, LastRun, Paths, State, Step};
use crate::{NAME, compile, exit, fallback};

pub fn run(root: &Path, all: bool) -> Result<u8> {
    let start = Instant::now();
    let paths = Paths::new(root);
    if !paths.config().exists() {
        bail!("this project is not set up: run `{NAME} init` first");
    }
    let _lock = state::lock(&paths)?;
    let config = state::load_config(&paths)?;
    if let Some(reason) = config.maven_only.first() {
        return fallback::run(
            &paths,
            &config,
            None,
            &format!("only Maven can run these tests ({reason})"),
            start,
        );
    }
    let jdk = jdk::detect()?;
    if jdk.fingerprint != config.jdk_fingerprint {
        return fallback::run(&paths, &config, Some(&jdk), "the JDK changed", start);
    }
    let inputs = state::fingerprint_inputs(root, &config.resource_dirs)?;
    if let Some(change) = state::first_change(&config.inputs, &inputs) {
        return fallback::run(&paths, &config, Some(&jdk), &change, start);
    }
    let mut log = state::new_log(&paths, if all { "test --all" } else { "test" })?;
    let every = format!("`{NAME} test --all` runs every test");
    let all = all.then_some(every.as_str());
    let outcome = execute(&paths, &config, &jdk, &mut log, start, all)?;
    report::print(&outcome.lines);
    Ok(outcome.code)
}

pub struct Outcome {
    pub lines: Vec<String>,
    pub code: u8,
    /// Present when the tests ran to the end.
    pub run: Option<RunResult>,
    pub compile_error: Option<String>,
}

/// Compile, choose the tests (all of them when `all` gives a reason), run them, report. The baseline is saved
/// only when the run finished: after a compile error or a dead JVM it stays as it was, so the next
/// run compares against the last good one.
pub fn execute(
    paths: &Paths,
    config: &Config,
    jdk: &Jdk,
    log: &mut File,
    start: Instant,
    all: Option<&str>,
) -> Result<Outcome> {
    run::ensure_runner(paths, config, jdk, log)?;
    if let Some(failure) = compile::compile_all(paths, config, jdk, log)? {
        let first = failure.errors.first().and_then(|e| e.first()).cloned();
        return Ok(Outcome {
            lines: report::compile(&failure, start.elapsed(), &[]),
            code: exit::COMPILE_FAILED,
            run: None,
            compile_error: first,
        });
    }

    let scan = graph::scan(paths)?;
    let graph = graph::build(&scan.classes);
    let tests: BTreeSet<String> = run::discover_tests(&paths.classes(Step::Test))?
        .into_iter()
        .collect();
    let baseline = state::load_state(paths);
    let selection = graph::select(&scan, &graph, baseline.as_ref(), &tests, all);
    write_selection(log, &selection)?;
    let project: BTreeSet<String> = scan
        .classes
        .iter()
        .map(|c| c.name.replace('/', "."))
        .collect();

    let classes: Vec<String> = selection.reasons.keys().cloned().collect();
    let result = if classes.is_empty() {
        RunResult {
            results: Vec::new(),
            complete: true,
            exit: String::new(),
            running: None,
        }
    } else {
        run::run_tests(paths, config, jdk, &classes, log)?
    };
    write_traces(&result, log)?;
    if !result.complete {
        return Ok(Outcome {
            lines: report::crash(&result, start.elapsed(), &project),
            code: exit::ERROR,
            run: None,
            compile_error: None,
        });
    }

    // Tests per class: from this run where they ran, from the baseline otherwise.
    let mut test_counts: BTreeMap<String, usize> = baseline
        .as_ref()
        .map(|b| {
            b.test_counts
                .iter()
                .filter(|(t, _)| tests.contains(*t))
                .map(|(t, n)| (t.clone(), *n))
                .collect()
        })
        .unwrap_or_default();
    for class in &classes {
        test_counts.insert(class.clone(), 0);
    }
    for result in &result.results {
        if let Some(class) = top_level_class(result) {
            *test_counts.entry(class).or_default() += 1;
        }
    }
    let pending: BTreeSet<String> = result
        .results
        .iter()
        .filter(|r| r.status == Status::Failed)
        .filter_map(top_level_class)
        .collect();

    let counts = Counts::of(&result.results);
    let lines = if classes.is_empty() {
        vec![
            "OK 0 affected tests. Nothing was verified beyond compilation.".to_string(),
            report::log_line(),
        ]
    } else {
        let total = test_counts.values().sum::<usize>().max(counts.ran());
        let spring = result
            .results
            .iter()
            .filter(|r| r.test)
            .filter(|r| {
                top_level_class(r).is_some_and(|c| {
                    matches!(selection.reasons.get(&c), Some(Reason::Spring { .. }))
                })
            })
            .count();
        let note = (spring > 0).then(|| format!("incl. {spring} Spring tests"));
        report::tests(
            &result,
            total,
            start.elapsed(),
            &project,
            &[],
            note.as_deref(),
        )
    };
    let code = if counts.failed > 0 {
        exit::TESTS_FAILED
    } else {
        exit::OK
    };

    let state = State {
        format: state::format(),
        classes: scan.hashes,
        graph,
        main_nodes: scan.main_nodes,
        pending,
        test_counts,
    };
    state::save_state(paths, &state)?;
    state::save_last_run(
        paths,
        &LastRun {
            changed: selection.changed.into_iter().collect(),
            reasons: selection.reasons,
            fallback: None,
        },
    )?;
    Ok(Outcome {
        lines,
        code,
        run: Some(result),
        compile_error: None,
    })
}

/// The test class a result belongs to, without `$Nested`.
pub fn top_level_class(result: &TestResult) -> Option<String> {
    result
        .class
        .as_deref()
        .map(|c| c.split('$').next().unwrap_or(c).to_string())
}

fn write_selection(log: &mut File, selection: &graph::Selection) -> Result<()> {
    writeln!(log, "== changed classes: {}", selection.changed.len())?;
    for class in &selection.changed {
        writeln!(log, "   {class}")?;
    }
    writeln!(log, "== selected test classes: {}", selection.reasons.len())?;
    for (test, reason) in &selection.reasons {
        let why = match reason {
            Reason::Reaches { path } => path.join(" -> "),
            Reason::Pending => "failed last time".to_string(),
            Reason::Spring { changed } => format!("Spring test, {changed} changed"),
            Reason::All { why } | Reason::Maven { why } => why.clone(),
        };
        writeln!(log, "   {test}: {why}")?;
    }
    Ok(())
}

/// The full stack traces go to the log; the report only shows the project's frames.
pub fn write_traces(result: &RunResult, log: &mut File) -> Result<()> {
    let failed: Vec<_> = result
        .results
        .iter()
        .filter(|r| r.status == Status::Failed)
        .collect();
    if failed.is_empty() {
        return Ok(());
    }
    writeln!(log, "\n== failures")?;
    for test in failed {
        writeln!(log, "-- {}", test.id)?;
        match test.failure.as_ref().and_then(|f| f.trace.as_deref()) {
            Some(trace) => writeln!(log, "{trace}")?,
            None => writeln!(log, "(no exception)")?,
        }
    }
    Ok(())
}
