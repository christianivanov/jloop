//! Running tests: the Java runner (compiled from source on the user's JDK), the test JVM and the
//! events it writes.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use walkdir::WalkDir;

use crate::compile::write_argfile;
use crate::jdk::Jdk;
use crate::state::{Config, Paths, Step};

/// The runner's source code. `init` compiles it with the project's JDK and JUnit.
const RUNNER_SOURCE: &str = include_str!("../runner/Runner.java");
const RUNNER_CLASS: &str = "jloop.runner.Runner";

/// Compiles the runner into `.jloop/runner/classes` unless it is already there for this JDK,
/// this JUnit Platform version and this runner source.
pub fn ensure_runner(paths: &Paths, config: &Config, jdk: &Jdk, log: &mut File) -> Result<()> {
    let dir = paths.runner();
    let stamp_file = dir.join("stamp");
    let stamp = format!(
        "jdk={}\njunit-platform={}\nsource={}\n",
        jdk.fingerprint,
        config.junit_platform_version,
        blake3::hash(RUNNER_SOURCE.as_bytes()).to_hex()
    );
    let classes = dir.join("classes");
    if fs::read_to_string(&stamp_file).is_ok_and(|s| s == stamp) && classes.is_dir() {
        return Ok(());
    }
    let source = dir
        .join("src")
        .join("jloop")
        .join("runner")
        .join("Runner.java");
    fs::create_dir_all(source.parent().unwrap())?;
    fs::write(&source, RUNNER_SOURCE)?;
    if classes.exists() {
        fs::remove_dir_all(&classes)?;
    }
    fs::create_dir_all(&classes)?;
    let mut classpath = config.test_dependencies.clone();
    classpath.extend(config.launcher.iter().cloned());
    let args = vec![
        "-d".to_string(),
        classes.display().to_string(),
        "-classpath".to_string(),
        join(&classpath),
        "--release".to_string(),
        "17".to_string(),
        "-proc:none".to_string(),
        "-nowarn".to_string(),
        source.display().to_string(),
    ];
    let argfile = dir.join("javac.args");
    write_argfile(&argfile, &args)?;
    writeln!(
        log,
        "== javac runner: {} @{}",
        jdk.javac().display(),
        argfile.display()
    )?;
    let output = Command::new(jdk.javac())
        .args(["-J-Duser.language=en", "-J-Duser.country=US"])
        .arg(format!("@{}", argfile.display()))
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("cannot run {}", jdk.javac().display()))?;
    log.write_all(&output.stderr)?;
    log.write_all(&output.stdout)?;
    if !output.status.success() {
        bail!(
            "cannot compile the test runner against junit-platform-launcher {} (see .jloop/last.log)",
            config.junit_platform_version
        );
    }
    fs::write(&stamp_file, stamp)?;
    Ok(())
}

/// Test classes as Surefire finds them by default: class files named `Test*`, `*Test`, `*Tests`
/// or `*TestCase`, but not nested classes (JUnit finds `@Nested` ones through their outer class).
pub fn discover_tests(test_classes: &Path) -> Result<Vec<String>> {
    let mut found = Vec::new();
    if !test_classes.is_dir() {
        return Ok(found);
    }
    for entry in WalkDir::new(test_classes).sort_by_file_name() {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type().is_file() || path.extension().is_none_or(|e| e != "class") {
            continue;
        }
        let rel = path.strip_prefix(test_classes)?.with_extension("");
        let name = rel.to_string_lossy().replace('/', ".");
        let simple = name.rsplit('.').next().unwrap_or(&name);
        if is_test_class_name(simple) {
            found.push(name);
        }
    }
    Ok(found)
}

pub fn is_test_class_name(simple: &str) -> bool {
    !simple.contains('$')
        && (simple.starts_with("Test")
            || simple.ends_with("Test")
            || simple.ends_with("Tests")
            || simple.ends_with("TestCase"))
}

/// Every class compiled from the project, by binary name: the frames worth showing in a trace.
pub fn project_classes(paths: &Paths) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for step in [Step::Main, Step::Test] {
        let dir = paths.classes(step);
        if !dir.is_dir() {
            continue;
        }
        for entry in WalkDir::new(&dir) {
            let entry = entry?;
            if entry.file_type().is_file() && entry.path().extension().is_some_and(|e| e == "class")
            {
                let rel = entry.path().strip_prefix(&dir)?.with_extension("");
                names.insert(rel.to_string_lossy().replace('/', "."));
            }
        }
    }
    Ok(names)
}

#[derive(Deserialize, Debug, Clone)]
pub struct Frame {
    pub class: String,
    pub method: String,
    pub file: Option<String>,
    pub line: i64,
}

#[derive(Deserialize, Debug, Clone)]
pub struct Failure {
    #[serde(rename = "type")]
    pub kind: String,
    pub assertion: bool,
    pub message: Option<String>,
    pub frames: Vec<Frame>,
    pub cause: Option<Box<Failure>>,
    pub trace: Option<String>,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum Status {
    Successful,
    Failed,
    /// An assumption did not hold: the test counts as skipped, as in Surefire.
    Aborted,
    Skipped,
}

#[derive(Deserialize, Debug, Clone)]
pub struct TestResult {
    pub id: String,
    /// False for a class whose setup failed or that is disabled as a whole.
    pub test: bool,
    pub display: String,
    pub class: Option<String>,
    pub method: Option<String>,
    pub status: Status,
    pub failure: Option<Failure>,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
enum Event {
    Start {
        display: String,
        class: Option<String>,
        method: Option<String>,
    },
    Finish(TestResult),
    Done,
}

pub struct RunResult {
    pub results: Vec<TestResult>,
    /// The runner wrote its last line: every selected test ran.
    pub complete: bool,
    /// How the JVM ended: `exited with code 1`, `was killed by signal 9`.
    pub exit: String,
    /// The test that had started but not finished when the JVM stopped.
    pub running: Option<String>,
}

/// Runs the given classes in a new JVM, from the project root, like Surefire.
pub fn run_tests(
    paths: &Paths,
    config: &Config,
    jdk: &Jdk,
    classes: &[String],
    log: &mut File,
) -> Result<RunResult> {
    let dir = paths.run();
    fs::create_dir_all(&dir)?;
    let events = dir.join("events.jsonl");
    let class_list = dir.join("classes.txt");
    let _ = fs::remove_file(&events);
    fs::write(&class_list, classes.join("\n") + "\n")?;

    let mut classpath: Vec<PathBuf> = vec![paths.classes(Step::Test), paths.classes(Step::Main)];
    classpath.extend(config.test_dependencies.iter().cloned());
    classpath.extend(config.launcher.iter().cloned());
    classpath.push(paths.runner().join("classes"));
    let args = vec![
        // Surefire enables assertions and sets `basedir` by default.
        "-ea".to_string(),
        format!("-Dbasedir={}", paths.root.display()),
        "-classpath".to_string(),
        join(&classpath),
        RUNNER_CLASS.to_string(),
        events.display().to_string(),
        class_list.display().to_string(),
    ];
    let argfile = dir.join("java.args");
    write_argfile(&argfile, &args)?;
    writeln!(
        log,
        "== java ({} test classes): {} @{}",
        classes.len(),
        jdk.java().display(),
        argfile.display()
    )?;
    writeln!(log, "== test output")?;
    log.flush()?;

    let status = Command::new(jdk.java())
        .arg(format!("@{}", argfile.display()))
        .current_dir(&paths.root)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?)
        .status()
        .with_context(|| format!("cannot run {}", jdk.java().display()))?;

    let text = fs::read_to_string(&events).unwrap_or_default();
    let mut result = parse_events(&text)?;
    result.exit = match (
        status.code(),
        std::os::unix::process::ExitStatusExt::signal(&status),
    ) {
        (Some(code), _) => format!("exited with code {code}"),
        (None, Some(signal)) => format!("was killed by signal {signal}"),
        (None, None) => "stopped".to_string(),
    };
    if result.complete && !status.success() {
        // The runner finished but the JVM did not exit cleanly: do not trust the run.
        result.complete = false;
    }
    Ok(result)
}

fn parse_events(text: &str) -> Result<RunResult> {
    let mut result = RunResult {
        results: Vec::new(),
        complete: false,
        exit: String::new(),
        running: None,
    };
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let event: Event = match serde_json::from_str(line) {
            Ok(event) => event,
            // A torn last line means the JVM died while writing it.
            Err(_) => break,
        };
        match event {
            Event::Start {
                display,
                class,
                method,
            } => {
                result.running = Some(match (class, method) {
                    (Some(class), Some(method)) => format!("{}.{method}", simple_name(&class)),
                    _ => display,
                });
            }
            Event::Finish(test) => {
                result.running = None;
                result.results.push(test);
            }
            Event::Done => result.complete = true,
        }
    }
    Ok(result)
}

pub fn simple_name(class: &str) -> &str {
    class.rsplit('.').next().unwrap_or(class)
}

fn join(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_surefire_default_names() {
        for name in ["MoneyTest", "MoneyTests", "TestMoney", "MoneyTestCase"] {
            assert!(is_test_class_name(name), "{name}");
        }
        for name in ["Money", "MoneyTest$Inner", "MoneyTestHelper"] {
            assert!(!is_test_class_name(name), "{name}");
        }
    }

    #[test]
    fn reads_events_and_notices_a_crash() {
        let text = r#"{"event":"start","id":"a","test":true,"display":"adds()","class":"x.MoneyTest","method":"adds"}
{"event":"finish","id":"a","test":true,"display":"adds()","class":"x.MoneyTest","method":"adds","status":"SUCCESSFUL"}
{"event":"start","id":"b","test":true,"display":"exits()","class":"x.CrashTest","method":"exits"}
"#;
        let result = parse_events(text).unwrap();
        assert!(!result.complete);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.running.as_deref(), Some("CrashTest.exits"));

        let done = format!("{text}{{\"event\":\"done\"}}\n");
        assert!(parse_events(&done).unwrap().complete);
    }

    #[test]
    fn a_torn_line_is_not_a_finished_run() {
        let text = "{\"event\":\"done\"}\n{\"event\":\"fin";
        let result = parse_events(text).unwrap();
        assert!(result.complete);
        let torn = "{\"event\":\"fin\n{\"event\":\"done\"}\n";
        assert!(!parse_events(torn).unwrap().complete);
    }
}
