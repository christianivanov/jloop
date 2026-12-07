//! `jloop test`: compile without Maven, run the tests, print the short report.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use anyhow::{Result, bail};

use crate::compile;
use crate::jdk::{self, Jdk};
use crate::report::{self, Counts};
use crate::run::{self, RunResult, Status};
use crate::state::{self, Config, Paths, State, Step};
use crate::{NAME, exit};

pub fn run(root: &Path, all: bool) -> Result<u8> {
    let start = Instant::now();
    let paths = Paths::new(root);
    if !paths.config().exists() {
        bail!("this project is not set up: run `{NAME} init` first");
    }
    let _lock = state::lock(&paths)?;
    let config = state::load_config(&paths)?;
    if !config.maven_only.is_empty() {
        let mut message =
            format!("only Maven can run this project's tests faithfully (found by `{NAME} init`):");
        for reason in config.maven_only.iter().take(report::MAX_LINES - 5) {
            message.push_str(&format!("\n  - {reason}"));
        }
        message.push_str("\n  The Maven fallback is not implemented yet: run `mvn test`.");
        bail!(message);
    }
    let jdk = jdk::detect()?;
    if jdk.fingerprint != config.jdk_fingerprint {
        bail!(
            "the JDK changed since `{NAME} init` (now {}): run `{NAME} init` again",
            jdk.home.display()
        );
    }
    let inputs = state::fingerprint_inputs(root, &config.resource_dirs)?;
    if let Some(change) = state::first_change(&config.inputs, &inputs) {
        bail!(
            "{change} since `{NAME} init`: run `{NAME} init` again (the Maven fallback is not implemented yet)"
        );
    }
    // Phase 1: test selection does not exist yet, so `jloop test` runs everything, like `--all`.
    let _ = all;
    let mut log = state::new_log(&paths, "test --all")?;
    let outcome = execute(&paths, &config, &jdk, &mut log, start)?;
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

/// Compile, run every test, report. Saves the state only when the run finished.
pub fn execute(
    paths: &Paths,
    config: &Config,
    jdk: &Jdk,
    log: &mut File,
    start: Instant,
) -> Result<Outcome> {
    run::ensure_runner(paths, config, jdk, log)?;
    if let Some(failure) = compile::compile_all(paths, config, jdk, log)? {
        let first = failure.errors.first().and_then(|e| e.first()).cloned();
        return Ok(Outcome {
            lines: report::compile(&failure, start.elapsed()),
            code: exit::COMPILE_FAILED,
            run: None,
            compile_error: first,
        });
    }
    let classes = run::discover_tests(&paths.classes(Step::Test))?;
    let project = run::project_classes(paths)?;
    let result = run::run_tests(paths, config, jdk, &classes, log)?;
    write_traces(&result, log)?;
    if !result.complete {
        return Ok(Outcome {
            lines: report::crash(&result, start.elapsed(), &project),
            code: exit::ERROR,
            run: None,
            compile_error: None,
        });
    }
    let counts = Counts::of(&result.results);
    let lines = report::tests(&result, counts.ran(), start.elapsed(), &project);
    let code = if counts.failed > 0 {
        exit::TESTS_FAILED
    } else {
        exit::OK
    };

    let mut state = State::new();
    state::hash_classes(&paths.classes(Step::Main), &mut state.classes, "main")?;
    state::hash_classes(&paths.classes(Step::Test), &mut state.classes, "test")?;
    state.total_tests = counts.ran();
    let mut pending: Vec<String> = result
        .results
        .iter()
        .filter(|r| r.status == Status::Failed)
        .filter_map(|r| {
            r.class
                .as_deref()
                .map(|c| c.split('$').next().unwrap_or(c).to_string())
        })
        .collect();
    pending.sort();
    pending.dedup();
    state.pending = pending;
    state::save_state(paths, &state)?;
    Ok(Outcome {
        lines,
        code,
        run: Some(result),
        compile_error: None,
    })
}

/// The full stack traces go to the log; the report only shows the project's frames.
fn write_traces(result: &RunResult, log: &mut File) -> Result<()> {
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
