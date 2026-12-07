//! Everything jloop keeps in `.jloop/`: paths, the lock, the configuration read from Maven during
//! `init`, the state of the last run and the fingerprints used to notice changes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::graph::{Graph, Reason};
use crate::{NAME, exit};

/// Bump when the layout of config.json or state.json changes: an old `.jloop/` then asks for a new
/// `init` instead of being misread.
const FORMAT: u32 = 2;

/// Paths inside `.jloop/`. Nothing outside this folder is ever written, except the `.gitignore`,
/// CLAUDE.md and AGENTS.md updates done by `init`.
pub struct Paths {
    pub root: PathBuf,
    pub dir: PathBuf,
}

impl Paths {
    pub fn new(root: &Path) -> Paths {
        Paths {
            root: root.to_path_buf(),
            dir: root.join(format!(".{NAME}")),
        }
    }
    pub fn lock(&self) -> PathBuf {
        self.dir.join("lock")
    }
    pub fn config(&self) -> PathBuf {
        self.dir.join("config.json")
    }
    pub fn state(&self) -> PathBuf {
        self.dir.join("state.json")
    }
    pub fn last_run(&self) -> PathBuf {
        self.dir.join("last-run.json")
    }
    pub fn last_log(&self) -> PathBuf {
        self.dir.join("last.log")
    }
    pub fn maven(&self) -> PathBuf {
        self.dir.join("maven")
    }
    pub fn resources(&self, step: Step) -> PathBuf {
        self.dir.join("resources").join(step.name())
    }
    pub fn build(&self) -> PathBuf {
        self.dir.join("build")
    }
    pub fn classes(&self, step: Step) -> PathBuf {
        self.build().join(match step {
            Step::Main => "classes",
            Step::Test => "test-classes",
        })
    }
    pub fn generated(&self, step: Step) -> PathBuf {
        self.build().join("generated").join(step.name())
    }
    pub fn runner(&self) -> PathBuf {
        self.dir.join("runner")
    }
    pub fn run(&self) -> PathBuf {
        self.dir.join("run")
    }
    /// A path relative to the project root, for messages.
    pub fn rel(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .display()
            .to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Main,
    Test,
}

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Step::Main => "main",
            Step::Test => "test",
        }
    }
}

/// Held while a command runs, so that two agents never build or run tests in the same project at
/// the same time. The operating system releases it if the process dies.
pub struct Lock {
    _file: File,
}

pub fn lock(paths: &Paths) -> Result<Lock> {
    fs::create_dir_all(&paths.dir)
        .with_context(|| format!("cannot create {}", paths.dir.display()))?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(paths.lock())
        .with_context(|| format!("cannot open {}", paths.lock().display()))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            eprintln!("waiting for another {NAME} command in this project to finish...");
            file.lock()
                .with_context(|| format!("cannot lock .{NAME}/lock"))?;
        }
        Err(TryLockError::Error(e)) => {
            return Err(e).with_context(|| format!("cannot lock .{NAME}/lock"));
        }
    }
    Ok(Lock { _file: file })
}

/// How to compile one source set, as Maven does it.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct JavacStep {
    pub source_roots: Vec<PathBuf>,
    /// Maven's classpath with its output folders already replaced by jloop's.
    pub classpath: Vec<PathBuf>,
    /// javac options taken from `mvn -X`, without the ones that name folders (-d, -classpath,
    /// -sourcepath, -s): jloop sets those itself.
    pub options: Vec<String>,
}

/// What `init` learned from Maven. Read-only afterwards.
#[derive(Serialize, Deserialize, Debug)]
pub struct Config {
    pub format: u32,
    /// The Maven command line prefix: `./mvnw` or the `mvn` found on PATH.
    pub maven: PathBuf,
    pub jdk_home: PathBuf,
    pub jdk_fingerprint: String,
    pub main: JavacStep,
    pub test: JavacStep,
    /// Dependencies on the test classpath, in Maven's order, without the project's own folders.
    pub test_dependencies: Vec<PathBuf>,
    /// junit-platform-launcher, when it had to be downloaded because the project does not have it.
    pub launcher: Option<PathBuf>,
    pub junit_platform_version: String,
    pub resource_dirs: Vec<PathBuf>,
    /// Maven's own output folders (`target/classes`, `target/test-classes`), read by the fallback.
    pub maven_main_out: PathBuf,
    pub maven_test_out: PathBuf,
    /// Where Surefire writes its XML reports.
    pub reports_dir: PathBuf,
    /// Reasons why only Maven can run this project's tests faithfully. Empty when jloop can.
    pub maven_only: Vec<String>,
    /// Fingerprints of pom.xml, .mvn/ and the resources at `init` time.
    pub inputs: BTreeMap<String, String>,
}

/// The baseline: what the code looked like after the last finished run.
#[derive(Serialize, Deserialize, Debug, Default)]
pub struct State {
    pub format: u32,
    /// blake3 of every compiled class, by `main/` or `test/` plus its path in the output folder.
    pub classes: BTreeMap<String, String>,
    /// The dependency graph of those classes.
    pub graph: Graph,
    /// Top-level classes compiled from src/main.
    pub main_nodes: BTreeSet<String>,
    /// Test classes that failed last time: they run again until they pass.
    pub pending: BTreeSet<String>,
    /// Tests per test class, as counted in the last run that ran it.
    pub test_counts: BTreeMap<String, usize>,
}

/// Why each test ran in the last `jloop test`, for `jloop why`.
#[derive(Serialize, Deserialize, Debug, Default)]
pub struct LastRun {
    /// Classes that changed since the run before, as graph nodes.
    pub changed: Vec<String>,
    /// Test classes that ran, and why.
    pub reasons: BTreeMap<String, Reason>,
    /// Set when Maven ran the tests instead of jloop.
    pub fallback: Option<String>,
}

pub fn save_config(paths: &Paths, config: &Config) -> Result<()> {
    write_json(&paths.config(), config)
}

pub fn load_config(paths: &Paths) -> Result<Config> {
    let path = paths.config();
    if !path.exists() {
        bail!("this project is not set up: run `{NAME} init` first");
    }
    let config: Config = read_json(&path)?;
    if config.format != FORMAT {
        bail!(".{NAME}/ was made by another version of {NAME}: run `{NAME} init` again");
    }
    Ok(config)
}

pub fn save_state(paths: &Paths, state: &State) -> Result<()> {
    write_json(&paths.state(), state)
}

/// The saved state, or `None` when there is none or it cannot be trusted: then every test runs.
pub fn load_state(paths: &Paths) -> Option<State> {
    let state: State = read_json(&paths.state()).ok()?;
    (state.format == FORMAT).then_some(state)
}

pub fn save_last_run(paths: &Paths, last: &LastRun) -> Result<()> {
    write_json(&paths.last_run(), last)
}

pub fn load_last_run(paths: &Paths) -> Option<LastRun> {
    read_json(&paths.last_run()).ok()
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let json = serde_json::to_string_pretty(value)?;
    // Write then rename, so an interrupted command never leaves a half-written file behind.
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).with_context(|| format!("cannot write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let text =
        fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    serde_json::from_str(&text)
        .with_context(|| format!("{} is damaged: run `{NAME} init` again", path.display()))
}

pub fn format() -> u32 {
    FORMAT
}

/// blake3 of a file, in hex.
pub fn hash_file(path: &Path) -> Result<String> {
    let bytes = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

/// Fingerprints of everything that sends jloop back to Maven when it changes: pom.xml, `.mvn/`
/// and the resource folders. Keys are paths relative to the project root.
pub fn fingerprint_inputs(
    root: &Path,
    resource_dirs: &[PathBuf],
) -> Result<BTreeMap<String, String>> {
    let mut inputs = BTreeMap::new();
    inputs.insert("pom.xml".to_string(), hash_file(&root.join("pom.xml"))?);
    let mut dirs = vec![root.join(".mvn")];
    dirs.extend(resource_dirs.iter().cloned());
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        for entry in WalkDir::new(&dir).sort_by_file_name() {
            let entry = entry?;
            if entry.file_type().is_file() {
                let rel = entry.path().strip_prefix(root).unwrap_or(entry.path());
                inputs.insert(rel.display().to_string(), hash_file(entry.path())?);
            }
        }
    }
    Ok(inputs)
}

/// The first difference between two sets of fingerprints, worded for the user.
pub fn first_change(
    before: &BTreeMap<String, String>,
    now: &BTreeMap<String, String>,
) -> Option<String> {
    for (path, hash) in now {
        match before.get(path) {
            None => return Some(format!("{path} was added")),
            Some(old) if old != hash => return Some(format!("{path} changed")),
            _ => {}
        }
    }
    before
        .keys()
        .find(|path| !now.contains_key(*path))
        .map(|path| format!("{path} was deleted"))
}

/// Starts a fresh `.jloop/last.log` and returns it.
pub fn new_log(paths: &Paths, title: &str) -> Result<File> {
    let mut log = File::create(paths.last_log())
        .with_context(|| format!("cannot write {}", paths.last_log().display()))?;
    writeln!(log, "== {NAME} {title}")?;
    Ok(log)
}

/// `jloop clean`: delete `.jloop/`.
pub fn clean(root: &Path) -> Result<u8> {
    let paths = Paths::new(root);
    if !paths.dir.exists() {
        println!("OK nothing to clean");
        return Ok(exit::OK);
    }
    let _lock = lock(&paths)?;
    fs::remove_dir_all(&paths.dir)
        .with_context(|| format!("cannot delete {}", paths.dir.display()))?;
    println!("OK deleted .{NAME}/");
    Ok(exit::OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn first_change_names_the_file() {
        let before = map(&[("pom.xml", "a"), ("src/main/resources/x", "b")]);
        assert_eq!(first_change(&before, &before), None);
        assert_eq!(
            first_change(
                &before,
                &map(&[("pom.xml", "z"), ("src/main/resources/x", "b")])
            ),
            Some("pom.xml changed".to_string())
        );
        assert_eq!(
            first_change(&before, &map(&[("pom.xml", "a")])),
            Some("src/main/resources/x was deleted".to_string())
        );
        assert_eq!(
            first_change(&map(&[("pom.xml", "a")]), &before),
            Some("src/main/resources/x was added".to_string())
        );
    }
}
