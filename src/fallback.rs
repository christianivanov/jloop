//! Handing over to Maven: when pom.xml, `.mvn/`, a resource or the JDK changed, or when the
//! project needs Maven anyway. The output is the same short report, built from Surefire's XML.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::time::{Instant, SystemTime};

use anyhow::{Result, bail};

use crate::graph::{self, Reason};
use crate::jdk::Jdk;
use crate::report::{self, Counts};
use crate::run::{self, RunResult};
use crate::state::{self, Config, LastRun, Paths, State};
use crate::test::{top_level_class, write_traces};
use crate::{NAME, compile, exit, init, maven};

/// Runs Maven and reports what it found. With a JDK (the project is normally run by jloop), Maven
/// runs as `-X clean test`, so that when it passes jloop can learn the new setup and baseline from
/// it; without one (only Maven will ever do) it is a plain `mvn test`.
pub fn run(
    paths: &Paths,
    config: &Config,
    jdk: Option<&Jdk>,
    reason: &str,
    start: Instant,
) -> Result<u8> {
    let rebuild = jdk.is_some();
    let args: &[&str] = if rebuild {
        &["-X", "clean", "test"]
    } else {
        &["test"]
    };
    let log_path = paths.last_log();
    eprintln!(
        "{NAME}: {reason}: running `mvn {}` (log: {})...",
        args.join(" "),
        paths.rel(&log_path)
    );
    let since = SystemTime::now();
    let green = maven::run(&config.maven, &paths.root, args, &log_path)?;
    let text = fs::read_to_string(&log_path).unwrap_or_default();

    let before = vec![format!("FALLBACK mvn test: {reason}")];
    let outputs = [config.maven_main_out.clone(), config.maven_test_out.clone()];
    let project = run::project_classes(&outputs)?;
    let results = maven::surefire_results(&config.reports_dir, since)?;
    let result = RunResult {
        results,
        complete: true,
        exit: String::new(),
        running: None,
    };
    let mut log = OpenOptions::new().append(true).open(&log_path)?;
    write_traces(&result, &mut log)?;
    let counts = Counts::of(&result.results);

    let (mut lines, code) = if counts.failed > 0 {
        (
            report::tests(
                &result,
                counts.ran(),
                start.elapsed(),
                &project,
                &before,
                None,
            ),
            exit::TESTS_FAILED,
        )
    } else if green {
        (
            report::tests(
                &result,
                counts.ran(),
                start.elapsed(),
                &project,
                &before,
                None,
            ),
            exit::OK,
        )
    } else if let Some(failure) = maven::compile_failure(&text, &paths.root) {
        (
            report::compile(&failure, start.elapsed(), &before),
            exit::COMPILE_FAILED,
        )
    } else {
        let mut lines = before.clone();
        lines.push("ERROR mvn test failed without failing tests:".to_string());
        let errors: Vec<&str> = text.lines().filter(|l| l.starts_with("[ERROR]")).collect();
        lines.extend(
            errors
                .iter()
                .take(8)
                .map(|l| format!("  {}", l.chars().take(200).collect::<String>())),
        );
        lines.push(report::log_line());
        (lines, exit::ERROR)
    };

    // Maven passed: learn the new setup and take this code as the new baseline. If that fails,
    // the next run simply falls back again.
    if green
        && let Some(jdk) = jdk
        && let Err(e) = refresh(paths, config, jdk, &text, &result)
    {
        lines.insert(
            lines.len() - 1,
            format!("WARNING {NAME} could not take this build as its new baseline: {e}"),
        );
    }

    let reasons = result
        .results
        .iter()
        .filter_map(top_level_class)
        .map(|class| {
            (
                class,
                Reason::Maven {
                    why: reason.to_string(),
                },
            )
        })
        .collect();
    state::save_last_run(
        paths,
        &LastRun {
            changed: Vec::new(),
            reasons,
            fallback: Some(reason.to_string()),
        },
    )?;
    report::print(&lines);
    Ok(code)
}

/// After a green `mvn -X clean test`: a new configuration, and a new baseline compiled by jloop.
fn refresh(
    paths: &Paths,
    old: &Config,
    jdk: &Jdk,
    maven_log: &str,
    maven_run: &RunResult,
) -> Result<()> {
    let debug = maven::parse_debug_log(maven_log);
    let mut config = init::learn(paths, jdk, &old.maven, &debug)?;
    if !config.maven_only.is_empty() {
        state::save_config(paths, &config)?;
        return Ok(());
    }
    let mut log = OpenOptions::new().append(true).open(paths.last_log())?;
    run::ensure_runner(paths, &config, jdk, &mut log)?;
    if let Some(failure) = compile::compile_all(paths, &config, jdk, &mut log)? {
        let first = failure
            .errors
            .first()
            .and_then(|e| e.first())
            .cloned()
            .unwrap_or_default();
        config.maven_only.push(format!(
            "{NAME} cannot compile what Maven compiles: {first}"
        ));
        state::save_config(paths, &config)?;
        bail!("it cannot compile what Maven compiles: {first}");
    }
    let scan = graph::scan(paths)?;
    let graph = graph::build(&scan.classes);
    let mut test_counts: BTreeMap<String, usize> = BTreeMap::new();
    for result in &maven_run.results {
        if let Some(class) = top_level_class(result) {
            *test_counts.entry(class).or_default() += 1;
        }
    }
    let state = State {
        format: state::format(),
        classes: scan.hashes,
        graph,
        main_nodes: scan.main_nodes,
        pending: Default::default(),
        test_counts,
    };
    state::save_config(paths, &config)?;
    state::save_state(paths, &state)?;
    Ok(())
}
