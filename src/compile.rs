//! Compiling with javac, the way Maven does: same options, same classpath, but into `.jloop/`.
//! Always the whole module, into fresh folders: no incremental compilation in v0.1.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use walkdir::WalkDir;

use crate::jdk::Jdk;
use crate::state::{Config, JavacStep, Paths, Step};

/// javac said no.
pub struct CompileFailure {
    pub step: Step,
    /// Each error with the lines javac printed under it, paths relative to the project root.
    pub errors: Vec<Vec<String>>,
}

/// Compiles main, then test. `Ok(Some(..))` when the code does not compile.
pub fn compile_all(
    paths: &Paths,
    config: &Config,
    jdk: &Jdk,
    log: &mut File,
) -> Result<Option<CompileFailure>> {
    let build = paths.build();
    if build.exists() {
        fs::remove_dir_all(&build).with_context(|| format!("cannot delete {}", build.display()))?;
    }
    for (step, javac_step) in [(Step::Main, &config.main), (Step::Test, &config.test)] {
        let out = paths.classes(step);
        fs::create_dir_all(&out)?;
        fs::create_dir_all(paths.generated(step))?;
        // Resources first: javac may then overwrite what annotation processors generate.
        copy_tree(&paths.resources(step), &out)?;
        if let Some(errors) = compile(paths, jdk, step, javac_step, log)? {
            return Ok(Some(CompileFailure { step, errors }));
        }
    }
    Ok(None)
}

fn compile(
    paths: &Paths,
    jdk: &Jdk,
    step: Step,
    javac: &JavacStep,
    log: &mut File,
) -> Result<Option<Vec<Vec<String>>>> {
    let sources = java_sources(&javac.source_roots)?;
    if sources.is_empty() {
        writeln!(log, "== javac {}: no sources", step.name())?;
        return Ok(None);
    }
    let mut args: Vec<String> = javac.options.clone();
    args.push("-d".into());
    args.push(paths.classes(step).display().to_string());
    args.push("-classpath".into());
    args.push(join_paths(&javac.classpath));
    args.push("-sourcepath".into());
    args.push(join_paths(&javac.source_roots));
    args.push("-s".into());
    args.push(paths.generated(step).display().to_string());
    args.extend(sources.iter().map(|s| s.display().to_string()));

    let argfile = paths.build().join(format!("javac-{}.args", step.name()));
    write_argfile(&argfile, &args)?;
    writeln!(
        log,
        "== javac {} ({} sources): {} @{}",
        step.name(),
        sources.len(),
        jdk.javac().display(),
        argfile.display()
    )?;
    log.flush()?;

    // English messages whatever the user's locale, so the diagnostics can be read back.
    let output = Command::new(jdk.javac())
        .args(["-J-Duser.language=en", "-J-Duser.country=US"])
        .arg(format!("@{}", argfile.display()))
        .current_dir(&paths.root)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("cannot run {}", jdk.javac().display()))?;
    let text = String::from_utf8_lossy(&output.stderr).to_string()
        + &String::from_utf8_lossy(&output.stdout);
    log.write_all(text.as_bytes())?;
    if output.status.success() {
        return Ok(None);
    }
    let root = format!("{}/", paths.root.display());
    let mut errors = parse_errors(&text.replace(&root, ""));
    if errors.is_empty() {
        // javac failed without a diagnostic we recognise: show what it said.
        errors.push(
            text.lines()
                .filter(|l| !l.trim().is_empty())
                .take(5)
                .map(String::from)
                .collect(),
        );
    }
    Ok(Some(errors))
}

/// Every `.java` file under the source roots, sorted for a stable order.
pub fn java_sources(roots: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut sources = Vec::new();
    for root in roots.iter().filter(|r| r.is_dir()) {
        for entry in WalkDir::new(root).sort_by_file_name() {
            let entry = entry?;
            if entry.file_type().is_file() && entry.path().extension().is_some_and(|e| e == "java")
            {
                sources.push(entry.into_path());
            }
        }
    }
    Ok(sources)
}

fn join_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(":")
}

/// javac and java argument files: one quoted argument per line, with `\` and `"` escaped.
pub fn write_argfile(path: &Path, args: &[String]) -> Result<()> {
    let mut text = String::new();
    for arg in args {
        text.push('"');
        text.push_str(&arg.replace('\\', "\\\\").replace('"', "\\\""));
        text.push_str("\"\n");
    }
    fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))
}

/// Copies a folder's files into another, keeping the layout.
pub fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    for entry in WalkDir::new(from) {
        let entry = entry?;
        let target = to.join(entry.path().strip_prefix(from)?);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            fs::copy(entry.path(), &target)
                .with_context(|| format!("cannot copy {}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Splits javac's output into errors. Each error is its first line plus the lines javac prints
/// under it (source line, caret, symbol, location). Warnings and notes are dropped.
pub fn parse_errors(output: &str) -> Vec<Vec<String>> {
    let mut errors: Vec<Vec<String>> = Vec::new();
    let mut in_error = false;
    for line in output.lines() {
        match diagnostic_kind(line) {
            Some(kind) => {
                in_error = kind == "error";
                if in_error {
                    errors.push(vec![line.to_string()]);
                }
            }
            None if is_summary(line) => in_error = false,
            None => {
                if in_error && let Some(error) = errors.last_mut() {
                    error.push(line.to_string());
                }
            }
        }
    }
    errors
}

/// `Foo.java:12: error: ...` or a bare `error: ...` gives `Some("error")`.
fn diagnostic_kind(line: &str) -> Option<&'static str> {
    for kind in ["error", "warning", "Note"] {
        if line.starts_with(&format!("{kind}: ")) {
            return Some(if kind == "error" { "error" } else { "other" });
        }
        if let Some(pos) = line.find(&format!(": {kind}: ")) {
            let location = &line[..pos];
            if let Some((file, number)) = location.rsplit_once(':')
                && file.ends_with(".java")
                && number.chars().all(|c| c.is_ascii_digit())
            {
                return Some(if kind == "error" { "error" } else { "other" });
            }
        }
    }
    if line.starts_with("Note: ") || line.starts_with("warning: ") {
        return Some("other");
    }
    None
}

/// `3 errors`, `1 warning`.
fn is_summary(line: &str) -> bool {
    let mut words = line.split_whitespace();
    let (Some(number), Some(word), None) = (words.next(), words.next(), words.next()) else {
        return false;
    };
    number.chars().all(|c| c.is_ascii_digit())
        && ["error", "errors", "warning", "warnings"].contains(&word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_javac_output_into_errors() {
        let output = "\
src/main/java/a/Money.java:21: warning: [deprecation] old() in A has been deprecated
        old();
        ^
src/main/java/a/Money.java:22: error: cannot find symbol
        return of(amount.add(other.amnt));
                                  ^
  symbol:   variable amnt
  location: variable other of type Money
src/main/java/a/Loan.java:3: error: ';' expected
import java.math.BigDecimal
                           ^
Note: Some input files use unchecked or unsafe operations.
2 errors
1 warning
";
        let errors = parse_errors(output);
        assert_eq!(errors.len(), 2);
        assert_eq!(
            errors[0][0],
            "src/main/java/a/Money.java:22: error: cannot find symbol"
        );
        assert_eq!(errors[0].len(), 5);
        assert_eq!(
            errors[1],
            [
                "src/main/java/a/Loan.java:3: error: ';' expected",
                "import java.math.BigDecimal",
                "                           ^",
            ]
        );
    }

    #[test]
    fn keeps_errors_without_a_file() {
        let errors =
            parse_errors("error: invalid flag: -foo\nUsage: javac <options> <source files>\n");
        assert_eq!(
            errors,
            [vec![
                "error: invalid flag: -foo".to_string(),
                "Usage: javac <options> <source files>".to_string()
            ]]
        );
    }

    #[test]
    fn quotes_argfile_entries() {
        let dir = std::env::temp_dir().join(format!("jloop-argfile-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("args");
        write_argfile(&file, &["-d".into(), "/a b/c\"d\\e".into()]).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "\"-d\"\n\"/a b/c\\\"d\\\\e\"\n"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
