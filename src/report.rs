//! The short output an agent reads: at most 40 lines, the summary first and the log path last.

use std::collections::BTreeSet;
use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::Duration;

use crate::compile::CompileFailure;
use crate::run::{Failure, RunResult, Status, TestResult, simple_name};
use crate::{NAME, exit};

pub const MAX_LINES: usize = 40;
pub const MAX_FAILURES: usize = 10;
pub const MAX_TRACE_LINES: usize = 5;
const MAX_MESSAGE_LINES: usize = 3;

pub fn log_line() -> String {
    format!("log: .{NAME}/last.log")
}

/// Prints lines to stdout. Colour only on a terminal, and never with NO_COLOR set.
pub fn print(lines: &[String]) {
    let colour = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    for (i, line) in lines.iter().enumerate() {
        if colour && i == 0 {
            println!("{}", paint(line));
        } else {
            println!("{line}");
        }
    }
}

fn paint(line: &str) -> String {
    for (word, code) in [
        ("OK", 32),
        ("FAIL", 31),
        ("COMPILE ERROR", 31),
        ("ERROR", 31),
        ("WARNING", 33),
    ] {
        if let Some(rest) = line
            .strip_prefix(word)
            .filter(|r| r.starts_with(' ') || r.is_empty())
        {
            return format!("\x1b[1;{code}m{word}\x1b[0m{rest}");
        }
    }
    line.to_string()
}

/// For errors of jloop itself or of the setup: exit code 3.
pub fn fatal(error: &anyhow::Error) -> ExitCode {
    let mut lines = vec![format!("ERROR {error}")];
    lines.extend(error.chain().skip(1).map(|cause| format!("  {cause}")));
    lines.truncate(MAX_LINES);
    print(&lines);
    ExitCode::from(exit::ERROR)
}

/// The summary line plus as many whole blocks as fit, never more than MAX_LINES in all. The first
/// and the last line always show; blocks are never cut in half.
pub fn fit(head: Vec<String>, blocks: &[Vec<String>], noun: &str, tail: String) -> Vec<String> {
    let room = MAX_LINES.saturating_sub(head.len() + 1);
    let mut lines = head;
    let mut used = 0;
    let mut shown = 0;
    for (i, block) in blocks.iter().enumerate().take(MAX_FAILURES) {
        let more_after = i + 1 < blocks.len();
        let needed = block.len() + usize::from(more_after);
        if used + needed > room {
            break;
        }
        lines.extend(block.iter().cloned());
        used += block.len();
        shown += 1;
    }
    let hidden = blocks.len() - shown;
    if hidden > 0 {
        lines.push(format!("... and {hidden} more {noun} (see log)"));
    }
    lines.push(tail);
    lines
}

pub struct Counts {
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
}

impl Counts {
    pub fn of(results: &[TestResult]) -> Counts {
        let count = |pred: &dyn Fn(&TestResult) -> bool| results.iter().filter(|r| pred(r)).count();
        Counts {
            passed: count(&|r| r.test && r.status == Status::Successful),
            failed: count(&|r| r.status == Status::Failed),
            skipped: count(&|r| matches!(r.status, Status::Skipped | Status::Aborted)),
        }
    }
    pub fn ran(&self) -> usize {
        self.passed + self.failed + self.skipped
    }
    pub fn describe(&self) -> String {
        let mut parts = vec![format!("{} passed", self.passed)];
        if self.failed > 0 {
            parts.push(format!("{} failed", self.failed));
        }
        if self.skipped > 0 {
            parts.push(format!("{} skipped", self.skipped));
        }
        parts.join(", ")
    }
}

pub fn seconds(elapsed: Duration) -> String {
    format!("{:.1}s", elapsed.as_secs_f64())
}

/// A finished run. `total` is how many tests the project has.
/// A finished run. `total` is how many tests the project has; `before` goes above the summary
/// (the FALLBACK line); `note` ends up inside the summary's parentheses.
pub fn tests(
    result: &RunResult,
    total: usize,
    elapsed: Duration,
    project: &BTreeSet<String>,
    before: &[String],
    note: Option<&str>,
) -> Vec<String> {
    let counts = Counts::of(&result.results);
    let mut head = before.to_vec();
    if counts.ran() == 0 {
        head.push("OK 0 tests found. Nothing was verified beyond compilation.".to_string());
        head.push(log_line());
        return head;
    }
    let word = if counts.failed > 0 { "FAIL" } else { "OK" };
    let note = note.map(|n| format!(", {n}")).unwrap_or_default();
    head.push(format!(
        "{word} {} ({} of {total} tests, {}{note})",
        counts.describe(),
        counts.ran(),
        seconds(elapsed)
    ));
    let blocks = failure_blocks(&result.results, project);
    fit(head, &blocks, "failures", log_line())
}

/// The JVM stopped before the runner wrote its last line.
pub fn crash(result: &RunResult, elapsed: Duration, project: &BTreeSet<String>) -> Vec<String> {
    let counts = Counts::of(&result.results);
    let head = format!(
        "ERROR the test JVM {} before the tests finished ({})",
        result.exit,
        seconds(elapsed)
    );
    let mut blocks = Vec::new();
    let mut context = Vec::new();
    if let Some(running) = &result.running {
        context.push(format!("  it was running {running}"));
    }
    context.push(format!("  finished before that: {}", counts.describe()));
    blocks.push(context);
    blocks.extend(failure_blocks(&result.results, project));
    fit(vec![head], &blocks, "failures", log_line())
}

pub fn compile(failure: &CompileFailure, elapsed: Duration, before: &[String]) -> Vec<String> {
    let n = failure.errors.len();
    let mut head = before.to_vec();
    head.push(format!(
        "COMPILE ERROR {n} {} in {} sources ({})",
        if n == 1 { "error" } else { "errors" },
        failure.step.name(),
        seconds(elapsed)
    ));
    let blocks: Vec<Vec<String>> = failure
        .errors
        .iter()
        .map(|e| e.iter().take(MAX_TRACE_LINES).cloned().collect())
        .collect();
    fit(head, &blocks, "errors", log_line())
}

fn failure_blocks(results: &[TestResult], project: &BTreeSet<String>) -> Vec<Vec<String>> {
    results
        .iter()
        .filter(|r| r.status == Status::Failed)
        .map(|r| failure_block(r, project))
        .collect()
}

/// ```text
/// CuotaServiceTest.redondea:84
///   expected 2.10 but was 2.15
///   at CuotaService.redondear(CuotaService.java:41)
/// ```
pub fn failure_block(test: &TestResult, project: &BTreeSet<String>) -> Vec<String> {
    let class = test.class.as_deref().unwrap_or("");
    let mut name = match (&test.method, class) {
        (Some(method), _) => format!("{}.{method}{}", simple_name(class), invocation(&test.id)),
        (None, "") => test.display.clone(),
        (None, class) => simple_name(class).to_string(),
    };
    let Some(failure) = &test.failure else {
        return vec![name, "  failed without an exception".to_string()];
    };
    // The frame of the test itself gives the line in the header; frames above it come from the
    // code under test.
    let own = failure
        .frames
        .iter()
        .position(|f| f.class == class && test.method.as_deref() == Some(f.method.as_str()))
        .or_else(|| {
            failure
                .frames
                .iter()
                .position(|f| !class.is_empty() && f.class == class)
        });
    if let Some(i) = own
        && failure.frames[i].line > 0
    {
        name.push_str(&format!(":{}", failure.frames[i].line));
    }
    let mut block = vec![name];
    block.extend(message_lines(failure));

    let root = root_cause(failure);
    let trace_room = if root.is_some() {
        MAX_TRACE_LINES - 1
    } else {
        MAX_TRACE_LINES
    };
    let above = &failure.frames[..own.unwrap_or(failure.frames.len())];
    block.extend(
        above
            .iter()
            .filter(|f| project.contains(&f.class))
            .take(trace_room)
            .map(|f| {
                format!(
                    "  at {}.{}({}:{})",
                    simple_name(&f.class),
                    f.method,
                    f.file.as_deref().unwrap_or("?"),
                    f.line
                )
            }),
    );
    if let Some(cause) = root {
        let first = cause
            .message
            .as_deref()
            .and_then(|m| m.lines().next())
            .unwrap_or("");
        let text = format!("  caused by {}: {first}", simple_name(&cause.kind));
        block.push(text.trim_end_matches([' ', ':']).to_string());
    }
    block
}

/// `[2]` for the second run of a parameterized or repeated test, empty otherwise.
fn invocation(id: &str) -> String {
    id.rsplit_once("-invocation:#")
        .or_else(|| id.rsplit_once("[dynamic-test:#"))
        .and_then(|(_, rest)| rest.strip_suffix(']'))
        .map(|n| format!("[{n}]"))
        .unwrap_or_default()
}

fn message_lines(failure: &Failure) -> Vec<String> {
    let kind = simple_name(&failure.kind);
    let message = failure
        .message
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty());
    let text = match (failure.assertion, message) {
        (true, Some(message)) => message.to_string(),
        (_, None) => kind.to_string(),
        (false, Some(message)) => format!("{kind}: {message}"),
    };
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect();
    let mut out: Vec<String> = lines
        .iter()
        .take(MAX_MESSAGE_LINES)
        .map(|l| format!("  {}", l.trim_start()))
        .collect();
    if lines.len() > MAX_MESSAGE_LINES {
        out.push("  ...".to_string());
    }
    out
}

/// The deepest cause, when the exception wraps another one.
fn root_cause(failure: &Failure) -> Option<&Failure> {
    let mut cause = failure.cause.as_deref()?;
    while let Some(next) = cause.cause.as_deref() {
        cause = next;
    }
    Some(cause)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::Frame;

    fn frame(class: &str, method: &str, line: i64) -> Frame {
        let file = format!("{}.java", simple_name(class).split('$').next().unwrap());
        Frame {
            class: class.into(),
            method: method.into(),
            file: Some(file),
            line,
        }
    }

    fn failed(class: &str, method: &str, failure: Failure) -> TestResult {
        TestResult {
            id: format!("[engine:junit-jupiter]/[class:{class}]/[method:{method}()]"),
            test: true,
            display: format!("{method}()"),
            class: Some(class.into()),
            method: Some(method.into()),
            status: Status::Failed,
            failure: Some(failure),
        }
    }

    fn project() -> BTreeSet<String> {
        ["a.CuotaService", "a.CuotaServiceTest"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    #[test]
    fn formats_a_failure_like_the_spec() {
        let failure = Failure {
            kind: "org.opentest4j.AssertionFailedError".into(),
            assertion: true,
            message: Some("expected 2.10 but was 2.15".into()),
            frames: vec![
                frame("org.junit.jupiter.api.AssertionUtils", "fail", 38),
                frame("a.CuotaService", "redondear", 41),
                frame("a.CuotaServiceTest", "redondea", 84),
                frame(
                    "java.base/jdk.internal.reflect.DirectMethodHandleAccessor",
                    "invoke",
                    103,
                ),
            ],
            cause: None,
            trace: None,
        };
        assert_eq!(
            failure_block(
                &failed("a.CuotaServiceTest", "redondea", failure),
                &project()
            ),
            [
                "CuotaServiceTest.redondea:84",
                "  expected 2.10 but was 2.15",
                "  at CuotaService.redondear(CuotaService.java:41)",
            ]
        );
    }

    #[test]
    fn names_exceptions_and_their_root_cause() {
        let cause = Failure {
            kind: "java.io.IOException".into(),
            assertion: false,
            message: Some("disk full".into()),
            frames: vec![],
            cause: None,
            trace: None,
        };
        let failure = Failure {
            kind: "java.lang.IllegalStateException".into(),
            assertion: false,
            message: None,
            frames: vec![frame("a.CuotaServiceTest", "guarda", 12)],
            cause: Some(Box::new(cause)),
            trace: None,
        };
        let mut test = failed("a.CuotaServiceTest", "guarda", failure);
        test.id.push_str("/[test-template-invocation:#3]");
        assert_eq!(
            failure_block(&test, &project()),
            [
                "CuotaServiceTest.guarda[3]:12",
                "  IllegalStateException",
                "  caused by IOException: disk full"
            ]
        );
    }

    #[test]
    fn never_prints_more_than_forty_lines() {
        let block = |i: usize| {
            (0..9)
                .map(|j| format!("failure {i} line {j}"))
                .collect::<Vec<_>>()
        };
        let blocks: Vec<Vec<String>> = (0..12).map(block).collect();
        let lines = fit(
            vec!["FAIL head".into()],
            &blocks,
            "failures",
            "log: x".into(),
        );
        assert!(lines.len() <= MAX_LINES);
        assert_eq!(lines[0], "FAIL head");
        assert_eq!(lines[lines.len() - 1], "log: x");
        // 4 blocks of 9 lines fit in 38 with the "more" line: 36 + 1.
        assert_eq!(lines[lines.len() - 2], "... and 8 more failures (see log)");
        assert_eq!(lines.len(), 1 + 36 + 1 + 1);
    }

    #[test]
    fn shows_at_most_ten_failures() {
        let blocks: Vec<Vec<String>> = (0..12).map(|i| vec![format!("T.t{i}")]).collect();
        let lines = fit(vec!["FAIL".into()], &blocks, "failures", "log".into());
        assert_eq!(lines.len(), 1 + 10 + 1 + 1);
        assert_eq!(lines[11], "... and 2 more failures (see log)");
    }

    #[test]
    fn all_blocks_without_the_more_line_when_they_fit() {
        let blocks: Vec<Vec<String>> = (0..2).map(|i| vec![format!("T.t{i}")]).collect();
        assert_eq!(
            fit(vec!["FAIL".into()], &blocks, "failures", "log".into()),
            ["FAIL", "T.t0", "T.t1", "log"]
        );
    }
}
