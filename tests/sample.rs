//! Phase 1 end to end on tests/fixtures/sample: `init`, then `test --all` when everything passes,
//! when tests fail, when the code does not compile and when the test JVM dies half way.
//!
//! Needs a JDK (17+) and Maven, as jloop itself does: `. dev/env.sh` sets them up. Set
//! JLOOP_SKIP_JAVA_TESTS=1 to skip on purpose.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const JLOOP: &str = env!("CARGO_BIN_EXE_jloop");

struct Out {
    code: i32,
    stdout: String,
}

fn jloop(dir: &Path, args: &[&str]) -> Out {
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

fn copy_dir(from: &Path, to: &Path) {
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

/// Every file under `target/` with its modification time.
fn snapshot(dir: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            }
            files.push((entry.path(), meta.modified().unwrap()));
        }
    }
    files.sort();
    files
}

/// Replaces text in a file and returns the original content.
fn edit(path: &Path, from: &str, to: &str) -> String {
    let original = fs::read_to_string(path).unwrap();
    assert!(original.contains(from), "{from} not in {}", path.display());
    fs::write(path, original.replace(from, to)).unwrap();
    original
}

fn check_format(out: &Out) {
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert!(lines.len() <= 40, "more than 40 lines");
    assert_eq!(lines.last().copied(), Some("log: .jloop/last.log"));
    assert!(!out.stdout.contains('\x1b'), "colours without a terminal");
}

#[test]
fn phase_one_on_the_sample_project() {
    if std::env::var_os("JLOOP_SKIP_JAVA_TESTS").is_some() {
        eprintln!("skipped: JLOOP_SKIP_JAVA_TESTS is set");
        return;
    }
    let has_maven = Command::new("mvn")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(
        has_maven,
        "this test needs Maven and a JDK on the PATH: run `. dev/env.sh` first"
    );

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sample");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("sample-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    copy_dir(&fixture, &dir);
    let main = dir.join("src/main/java/com/example/loans");
    let tests = dir.join("src/test/java/com/example/loans");

    // init: Maven and jloop agree, and the agents are told.
    let init = jloop(&dir, &["init"]);
    assert_eq!(init.code, 0);
    assert!(
        init.stdout
            .starts_with("OK jloop and Maven ran the same 15 tests (14 passed, 1 skipped)")
    );
    assert!(
        fs::read_to_string(dir.join("CLAUDE.md"))
            .unwrap()
            .contains("<!-- jloop:start -->")
    );
    assert!(
        fs::read_to_string(dir.join(".gitignore"))
            .unwrap()
            .contains(".jloop/")
    );

    // Green, without touching target/.
    let before = snapshot(&dir.join("target"));
    let green = jloop(&dir, &["test", "--all"]);
    assert_eq!(green.code, 0);
    assert!(
        green
            .stdout
            .starts_with("OK 14 passed, 1 skipped (15 of 15 tests, ")
    );
    check_format(&green);
    assert_eq!(
        snapshot(&dir.join("target")),
        before,
        "jloop wrote in target/"
    );

    // Broken tests: exit 1, the same failures as Maven.
    let money = edit(
        &main.join("Money.java"),
        "RoundingMode.HALF_EVEN",
        "RoundingMode.HALF_UP",
    );
    let calculator = edit(
        &main.join("LoanCalculator.java"),
        "principal.divide(months, MC)",
        "principal.divide(months)",
    );
    let failing = jloop(&dir, &["test", "--all"]);
    assert_eq!(failing.code, 1);
    assert!(
        failing
            .stdout
            .starts_with("FAIL 10 passed, 4 failed, 1 skipped (15 of 15 tests, ")
    );
    for header in [
        "LoanCalculatorTest.monthlyPaymentWithoutInterest:33",
        "LoanCalculatorTest$TotalInterest.isNeverNegative:67",
        "MoneyTest.roundsHalfEven[1]:29",
        "MoneyTest.roundsHalfEven[3]:29",
    ] {
        assert!(
            failing.stdout.lines().any(|l| l == header),
            "missing {header}"
        );
    }
    assert!(
        failing
            .stdout
            .contains("  at LoanCalculator.monthlyPayment(LoanCalculator.java:17)")
    );
    check_format(&failing);
    let maven = Command::new("mvn")
        .args(["-q", "-B", "test"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(!maven.status.success());
    let reports = fs::read_dir(dir.join("target/surefire-reports")).unwrap();
    let maven_failures: usize = reports
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "xml"))
        .map(|p| {
            let xml = fs::read_to_string(p).unwrap();
            xml.matches("<failure").count() + xml.matches("<error").count()
        })
        .sum();
    assert_eq!(maven_failures, 4, "Maven should fail the same 4 tests");
    fs::write(main.join("Money.java"), &money).unwrap();
    fs::write(main.join("LoanCalculator.java"), &calculator).unwrap();

    // Does not compile: exit 2 with javac's errors.
    let money = edit(
        &main.join("Money.java"),
        "amount.add(other.amount)",
        "amount.add(other.amnt)",
    );
    let broken = jloop(&dir, &["test", "--all"]);
    assert_eq!(broken.code, 2);
    assert!(
        broken
            .stdout
            .starts_with("COMPILE ERROR 1 error in main sources (")
    );
    assert!(
        broken
            .stdout
            .contains("src/main/java/com/example/loans/Money.java:21: error: cannot find symbol")
    );
    check_format(&broken);
    fs::write(main.join("Money.java"), &money).unwrap();

    // The JVM dies half way: exit 3, never green, and the state stays as it was.
    let state_before = fs::read_to_string(dir.join(".jloop/state.json")).unwrap();
    let exit_test = tests.join("OnShutdownTest.java");
    fs::write(
        &exit_test,
        "package com.example.loans;\n\nclass OnShutdownTest {\n    @org.junit.jupiter.api.Test\n    void stopsTheJvm() {\n        System.exit(1);\n    }\n}\n",
    )
    .unwrap();
    let crash = jloop(&dir, &["test", "--all"]);
    assert_eq!(crash.code, 3);
    assert!(
        crash
            .stdout
            .starts_with("ERROR the test JVM exited with code 1 before the tests finished")
    );
    assert!(
        crash
            .stdout
            .contains("  it was running OnShutdownTest.stopsTheJvm")
    );
    check_format(&crash);
    assert_eq!(
        fs::read_to_string(dir.join(".jloop/state.json")).unwrap(),
        state_before
    );
    fs::remove_file(&exit_test).unwrap();

    // Back to green.
    assert_eq!(jloop(&dir, &["test", "--all"]).code, 0);

    // A changed pom.xml is not silently ignored.
    edit(
        &dir.join("pom.xml"),
        "</project>",
        "<!-- changed -->\n</project>",
    );
    let stale = jloop(&dir, &["test", "--all"]);
    assert_eq!(stale.code, 3);
    assert!(
        stale
            .stdout
            .starts_with("ERROR pom.xml changed since `jloop init`")
    );

    // clean removes everything jloop made.
    assert_eq!(jloop(&dir, &["clean"]).code, 0);
    assert!(!dir.join(".jloop").exists());
    fs::remove_dir_all(&dir).unwrap();
}
