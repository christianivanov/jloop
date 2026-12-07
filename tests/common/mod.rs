//! Helpers for the end-to-end tests. They need a JDK (17+) and Maven on the PATH, as jloop
//! itself does: `. dev/env.sh` sets them up. JLOOP_SKIP_JAVA_TESTS=1 skips them on purpose.
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock};

pub const JLOOP: &str = env!("CARGO_BIN_EXE_jloop");

pub struct Out {
    pub code: i32,
    pub stdout: String,
}

impl Out {
    pub fn first_line(&self) -> &str {
        self.stdout.lines().next().unwrap_or("")
    }
}

pub fn jloop(dir: &Path, args: &[&str]) -> Out {
    let output = Command::new(JLOOP)
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run jloop");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    println!(
        "$ jloop {}\n{stdout}{}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    Out {
        code: output.status.code().expect("exit code"),
        stdout,
    }
}

/// False when the Java tests are skipped on purpose; panics when Maven is missing.
pub fn java_available() -> bool {
    if std::env::var_os("JLOOP_SKIP_JAVA_TESTS").is_some() {
        eprintln!("skipped: JLOOP_SKIP_JAVA_TESTS is set");
        return false;
    }
    let has_maven = Command::new("mvn")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(
        has_maven,
        "these tests need Maven and a JDK on the PATH: run `. dev/env.sh` first"
    );
    true
}

pub fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A copy of a fixture in Cargo's temporary folder.
pub fn fresh_copy(fixture: &str, tag: &str) -> PathBuf {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(fixture);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{fixture}-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    copy_dir(&from, &dir);
    dir
}

/// A copy of a fixture after a successful `jloop init`, shared by the tests of one file. The
/// guard keeps the tests from running at the same time.
pub fn shared_project(
    cell: &'static OnceLock<Mutex<PathBuf>>,
    fixture: &str,
) -> MutexGuard<'static, PathBuf> {
    let mutex = cell.get_or_init(|| {
        let dir = fresh_copy(fixture, "shared");
        let init = jloop(&dir, &["init"]);
        assert_eq!(init.code, 0, "jloop init failed");
        assert!(init.first_line().starts_with("OK "), "{}", init.stdout);
        Mutex::new(dir)
    });
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A change to a file, undone when dropped, even if the test fails.
pub struct Edit {
    path: PathBuf,
    original: Option<String>,
}

impl Drop for Edit {
    fn drop(&mut self) {
        match &self.original {
            Some(text) => fs::write(&self.path, text).unwrap(),
            None => {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

/// Replaces text in a file.
pub fn edit(path: &Path, from: &str, to: &str) -> Edit {
    let original = fs::read_to_string(path).unwrap();
    assert!(
        original.contains(from),
        "`{from}` not in {}",
        path.display()
    );
    fs::write(path, original.replace(from, to)).unwrap();
    Edit {
        path: path.to_path_buf(),
        original: Some(original),
    }
}

/// Deletes a file.
pub fn delete(path: &Path) -> Edit {
    let original = fs::read_to_string(path).unwrap();
    fs::remove_file(path).unwrap();
    Edit {
        path: path.to_path_buf(),
        original: Some(original),
    }
}

/// Creates a new file.
pub fn create(path: &Path, text: &str) -> Edit {
    assert!(!path.exists());
    fs::write(path, text).unwrap();
    Edit {
        path: path.to_path_buf(),
        original: None,
    }
}

/// Simple names of the test classes that ran in the last `jloop test`.
pub fn last_selected(dir: &Path) -> BTreeSet<String> {
    let text = fs::read_to_string(dir.join(".jloop/last-run.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    json["reasons"]
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.rsplit('.').next().unwrap().to_string())
        .collect()
}

pub fn names(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// Back to a clean baseline after a scenario: one run that passes.
pub fn settle(dir: &Path) {
    let out = jloop(dir, &["test"]);
    assert_eq!(out.code, 0, "the project did not go back to green");
}

/// The output stays within the format of the spec.
pub fn check_format(out: &Out) {
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert!(lines.len() <= 40, "more than 40 lines");
    assert_eq!(lines.last().copied(), Some("log: .jloop/last.log"));
    assert!(!out.stdout.contains('\x1b'), "colours without a terminal");
}
