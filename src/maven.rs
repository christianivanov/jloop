//! Everything that talks to Maven or reads what it writes: running it, the `-X` log (javac options
//! and the plugins that ran), `help:effective-pom` and the Surefire XML reports.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use roxmltree::{Document, Node};

use crate::compile::CompileFailure;
use crate::run::{Failure, Frame, Status, TestResult};
use crate::state::Step;

/// `./mvnw` when the project has it, otherwise `mvn` from the PATH.
pub fn find(root: &Path) -> Result<PathBuf> {
    let wrapper = root.join("mvnw");
    if wrapper.is_file() {
        return Ok(wrapper);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("mvn"))
        .find(|candidate| candidate.is_file())
        .context("Maven not found: install it or add the Maven wrapper (./mvnw) to the project")
}

/// Runs Maven in batch mode in the project root with all output going to `log`. Returns whether
/// it succeeded.
pub fn run(maven: &Path, root: &Path, args: &[&str], log: &Path) -> Result<bool> {
    let out = File::create(log).with_context(|| format!("cannot write {}", log.display()))?;
    let status = Command::new(maven)
        .args(["--batch-mode", "--no-transfer-progress"])
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .status()
        .with_context(|| format!("cannot run {}", maven.display()))?;
    Ok(status.success())
}

/// One plugin goal that ran, from the `--- compiler:3.14.1:compile (default-compile) @ app ---`
/// lines.
#[derive(Debug, PartialEq, Eq)]
pub struct Mojo {
    /// Short plugin name: `compiler`, `surefire`, `jacoco`...
    pub plugin: String,
    pub goal: String,
    pub execution: String,
}

impl Mojo {
    pub fn label(&self) -> String {
        format!("{}:{} ({})", self.plugin, self.goal, self.execution)
    }
}

/// What one compiler execution printed under `-X`.
#[derive(Debug, Default, Clone)]
pub struct CompileDebug {
    pub classpath: Vec<PathBuf>,
    pub source_roots: Vec<PathBuf>,
    /// The `Command line options:` line, split into arguments.
    pub options: Vec<String>,
}

#[derive(Debug, Default)]
pub struct DebugLog {
    /// The JDK Maven ran on (`Java version: ..., runtime: <path>`).
    pub java_runtime: Option<PathBuf>,
    pub mojos: Vec<Mojo>,
    /// By execution id: `default-compile`, `default-testCompile`.
    pub compiles: BTreeMap<String, CompileDebug>,
    /// `[ERROR]` lines, to explain a failed build.
    pub errors: Vec<String>,
}

pub fn parse_debug_log(text: &str) -> DebugLog {
    let mut log = DebugLog::default();
    let mut lines = text.lines().peekable();
    let mut current: Option<String> = None; // execution id of the running compiler goal
    while let Some(line) = lines.next() {
        if let Some(rest) = line.strip_prefix("Java version: ") {
            if let Some((_, runtime)) = rest.split_once("runtime: ") {
                log.java_runtime = Some(PathBuf::from(runtime.trim()));
            }
        } else if let Some(mojo) = parse_mojo_header(line) {
            current = (mojo.plugin == "compiler").then(|| mojo.execution.clone());
            log.mojos.push(mojo);
        } else if line.starts_with("[ERROR]") {
            log.errors.push(line.to_string());
        } else if let Some(execution) = &current {
            let entry = log.compiles.entry(execution.clone()).or_default();
            match line {
                "[DEBUG] Classpath:" => entry.classpath = debug_list(&mut lines),
                "[DEBUG] Source roots:" => entry.source_roots = debug_list(&mut lines),
                "[DEBUG] Command line options:" => {
                    if let Some(options) = lines.next().and_then(|l| l.strip_prefix("[DEBUG] ")) {
                        entry.options = split_options(options);
                    }
                }
                _ => {}
            }
        }
    }
    log.compiles.retain(|_, debug| !debug.options.is_empty());
    log
}

/// The indented `[DEBUG]  <path>` lines that follow a heading.
fn debug_list<'a>(lines: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>) -> Vec<PathBuf> {
    let mut items = Vec::new();
    while let Some(item) = lines.peek().and_then(|l| l.strip_prefix("[DEBUG]  ")) {
        items.push(PathBuf::from(item.trim()));
        lines.next();
    }
    items
}

/// `[INFO] --- compiler:3.14.1:compile (default-compile) @ app ---`. Maven 3.8 prints the full
/// artifact id (`maven-compiler-plugin`) instead of the prefix.
fn parse_mojo_header(line: &str) -> Option<Mojo> {
    let rest = line.strip_prefix("[INFO] --- ")?.strip_suffix(" ---")?;
    let (goal_part, rest) = rest.split_once(" (")?;
    let (execution, _) = rest.split_once(") @ ")?;
    let mut parts = goal_part.split(':');
    let plugin = parts.next()?;
    let _version = parts.next()?;
    let goal = parts.next()?;
    let plugin = plugin
        .strip_prefix("maven-")
        .and_then(|p| p.strip_suffix("-plugin"))
        .or_else(|| plugin.strip_suffix("-maven-plugin"))
        .unwrap_or(plugin);
    Some(Mojo {
        plugin: plugin.to_string(),
        goal: goal.to_string(),
        execution: execution.to_string(),
    })
}

/// javac options that take a value.
const OPTIONS_WITH_VALUE: &[&str] = &[
    "-d",
    "-s",
    "-h",
    "-cp",
    "-classpath",
    "--class-path",
    "-sourcepath",
    "--source-path",
    "-processorpath",
    "--processor-path",
    "--processor-module-path",
    "-processor",
    "-encoding",
    "--release",
    "-source",
    "--source",
    "-target",
    "--target",
    "-bootclasspath",
    "--boot-class-path",
    "-extdirs",
    "-endorseddirs",
    "--module-path",
    "-p",
    "--module-source-path",
    "--upgrade-module-path",
    "--system",
    "--add-modules",
    "--limit-modules",
    "--module",
    "-m",
    "--module-version",
    "--add-exports",
    "--add-reads",
    "--patch-module",
    "--default-module-for-created-files",
];

/// Maven prints the options joined by spaces, so a path with a space in it is ambiguous. A value
/// runs until the next word that starts with `-`, which works for every path that does not have
/// ` -` inside it.
pub fn split_options(line: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut expecting_value = false;
    for word in line.split(' ').filter(|w| !w.is_empty()) {
        if expecting_value {
            out.push(word.to_string());
            expecting_value = false;
        } else if word.starts_with('-') {
            expecting_value = OPTIONS_WITH_VALUE.contains(&word);
            out.push(word.to_string());
        } else if let Some(last) = out.last_mut() {
            // A value with spaces in it: glue it back together.
            last.push(' ');
            last.push_str(word);
        } else {
            out.push(word.to_string());
        }
    }
    out
}

/// Value of an option in a split option list.
pub fn option_value<'a>(options: &'a [String], names: &[&str]) -> Option<&'a str> {
    options
        .windows(2)
        .find(|w| names.contains(&w[0].as_str()))
        .map(|w| w[1].as_str())
}

/// Removes the options that name folders (jloop sets its own) and returns the rest.
pub fn portable_options(options: &[String]) -> Vec<String> {
    const OWN: &[&str] = &[
        "-d",
        "-s",
        "-cp",
        "-classpath",
        "--class-path",
        "-sourcepath",
        "--source-path",
    ];
    let mut out = Vec::new();
    let mut skip = false;
    for option in options {
        if skip {
            skip = false;
        } else if OWN.contains(&option.as_str()) {
            skip = true;
        } else {
            out.push(option.clone());
        }
    }
    out
}

/// The parts of `help:effective-pom` that jloop needs.
#[derive(Debug, Default)]
pub struct EffectivePom {
    pub packaging: String,
    pub modules: usize,
    pub properties: BTreeMap<String, String>,
    pub build_dir: Option<PathBuf>,
    pub resource_dirs: Vec<PathBuf>,
    /// Configuration keys of maven-surefire-plugin, at plugin and execution level.
    pub surefire_config: Vec<String>,
    /// Configuration keys of maven-compiler-plugin, at plugin and execution level.
    pub compiler_config: Vec<String>,
    /// `<argLine>` and the like can also come from a property: these are the plugins' raw values.
    pub surefire_values: BTreeMap<String, String>,
}

pub fn parse_effective_pom(xml: &str) -> Result<EffectivePom> {
    let doc = Document::parse(xml).context("cannot read the effective POM")?;
    let root = doc.root_element();
    if root.tag_name().name() == "projects" {
        bail!("multi-module projects are not supported yet");
    }
    let mut pom = EffectivePom {
        packaging: child_text(root, "packaging").unwrap_or("jar").to_string(),
        ..EffectivePom::default()
    };
    if let Some(modules) = child(root, "modules") {
        pom.modules = elements(modules).count();
    }
    if let Some(props) = child(root, "properties") {
        for prop in elements(props) {
            pom.properties.insert(
                prop.tag_name().name().to_string(),
                prop.text().unwrap_or("").trim().to_string(),
            );
        }
    }
    if let Some(build) = child(root, "build") {
        pom.build_dir = child_text(build, "directory").map(PathBuf::from);
        for (list, item) in [("resources", "resource"), ("testResources", "testResource")] {
            if let Some(resources) = child(build, list) {
                for resource in elements(resources).filter(|n| n.tag_name().name() == item) {
                    if let Some(dir) = child_text(resource, "directory") {
                        pom.resource_dirs.push(PathBuf::from(dir));
                    }
                }
            }
        }
        if let Some(plugins) = child(build, "plugins") {
            for plugin in elements(plugins) {
                let id = child_text(plugin, "artifactId").unwrap_or("");
                let target = match id {
                    "maven-surefire-plugin" => &mut pom.surefire_config,
                    "maven-compiler-plugin" => &mut pom.compiler_config,
                    _ => continue,
                };
                let mut configs: Vec<Node> = child(plugin, "configuration").into_iter().collect();
                if let Some(executions) = child(plugin, "executions") {
                    configs.extend(elements(executions).filter_map(|e| child(e, "configuration")));
                }
                for config in configs {
                    for key in elements(config) {
                        let name = key.tag_name().name().to_string();
                        if id == "maven-surefire-plugin" {
                            pom.surefire_values
                                .insert(name.clone(), key.text().unwrap_or("").trim().to_string());
                        }
                        if !target.contains(&name) {
                            target.push(name);
                        }
                    }
                }
            }
        }
    }
    Ok(pom)
}

fn elements<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(|n| n.is_element())
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    elements(node).find(|n| n.tag_name().name() == name)
}

fn child_text<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    child(node, name).and_then(|n| n.text()).map(str::trim)
}

/// Tests per class in Surefire's XML reports: (tests, skipped, failed or in error).
pub type ReportCounts = BTreeMap<String, (usize, usize, usize)>;

pub fn read_surefire_reports(dir: &Path) -> Result<ReportCounts> {
    let mut counts = ReportCounts::new();
    if !dir.is_dir() {
        return Ok(counts);
    }
    let mut files: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("TEST-") && n.ends_with(".xml"))
        })
        .collect();
    files.sort();
    for file in files {
        let text = fs::read_to_string(&file)?;
        let doc =
            Document::parse(&text).with_context(|| format!("cannot read {}", file.display()))?;
        for case in doc.descendants().filter(|n| n.has_tag_name("testcase")) {
            let class = case.attribute("classname").unwrap_or("").to_string();
            let entry = counts.entry(class).or_default();
            entry.0 += 1;
            if child(case, "skipped").is_some() {
                entry.1 += 1;
            }
            if child(case, "failure").is_some() || child(case, "error").is_some() {
                entry.2 += 1;
            }
        }
    }
    Ok(counts)
}

/// The file written by `dependency:build-classpath`: paths joined by the path separator.
pub fn read_classpath_file(path: &Path) -> Result<Vec<PathBuf>> {
    let text =
        fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(std::env::split_paths(text.trim())
        .filter(|p| !p.as_os_str().is_empty())
        .collect())
}

/// Surefire's XML reports written since `since`, as test results: what the fallback prints.
/// Older reports are ignored, so results from a previous build never pass for new ones.
pub fn surefire_results(dir: &Path, since: SystemTime) -> Result<Vec<TestResult>> {
    let mut results = Vec::new();
    if !dir.is_dir() {
        return Ok(results);
    }
    let mut files: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("TEST-") && n.ends_with(".xml"))
        })
        .filter(|p| {
            p.metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t >= since)
        })
        .collect();
    files.sort();
    for file in files {
        let text = fs::read_to_string(&file)?;
        let doc =
            Document::parse(&text).with_context(|| format!("cannot read {}", file.display()))?;
        for case in doc.descendants().filter(|n| n.has_tag_name("testcase")) {
            results.push(surefire_case(case));
        }
    }
    Ok(results)
}

fn surefire_case(case: Node) -> TestResult {
    let class = case.attribute("classname").unwrap_or("").to_string();
    let name = case.attribute("name").unwrap_or("");
    // `roundsHalfEven(String, String)[3]`: the method, and the invocation for the header.
    let method = name.split(['(', '[']).next().unwrap_or(name).to_string();
    let invocation = name
        .rsplit_once('[')
        .and_then(|(_, rest)| rest.strip_suffix(']'))
        .filter(|n| n.chars().all(|c| c.is_ascii_digit()));
    let mut id = format!("[surefire]/[class:{class}]/[method:{name}]");
    if let Some(n) = invocation {
        id.push_str(&format!("/[test-template-invocation:#{n}]"));
    }
    let problem = child(case, "failure").or_else(|| child(case, "error"));
    let status = if problem.is_some() {
        Status::Failed
    } else if child(case, "skipped").is_some() {
        Status::Skipped
    } else {
        Status::Successful
    };
    let failure = problem.map(|p| {
        let trace = p.text().unwrap_or("").to_string();
        let kind = p
            .attribute("type")
            .map(str::to_string)
            .or_else(|| {
                trace
                    .lines()
                    .next()
                    .map(|l| l.split(':').next().unwrap_or(l).trim().to_string())
            })
            .unwrap_or_default();
        parse_trace(
            &trace,
            kind,
            p.attribute("message").map(str::to_string),
            p.has_tag_name("failure"),
        )
    });
    TestResult {
        id,
        test: true,
        display: name.to_string(),
        class: Some(class),
        method: Some(method),
        status,
        failure,
    }
}

/// The frames of a printed stack trace, and its deepest `Caused by`.
fn parse_trace(trace: &str, kind: String, message: Option<String>, assertion: bool) -> Failure {
    let mut frames = Vec::new();
    let mut cause: Option<Failure> = None;
    for line in trace.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("Caused by: ") {
            let (kind, message) = match rest.split_once(": ") {
                Some((k, m)) => (k.to_string(), Some(m.to_string())),
                None => (rest.to_string(), None),
            };
            cause = Some(Failure {
                kind,
                assertion: false,
                message,
                frames: vec![],
                cause: None,
                trace: None,
            });
        } else if cause.is_none()
            && let Some(frame) = line.strip_prefix("at ").and_then(parse_frame)
        {
            frames.push(frame);
        }
    }
    Failure {
        kind,
        assertion,
        message,
        frames,
        cause: cause.map(Box::new),
        trace: Some(trace.to_string()),
    }
}

/// `com.x.Foo.bar(Foo.java:12)`, possibly with a `module/` prefix.
fn parse_frame(text: &str) -> Option<Frame> {
    let (qualified, location) = text.split_once('(')?;
    let qualified = qualified.rsplit('/').next()?;
    let (class, method) = qualified.rsplit_once('.')?;
    let location = location.strip_suffix(')')?;
    let (file, line) = match location.rsplit_once(':') {
        Some((file, line)) => (Some(file.to_string()), line.parse().unwrap_or(-1)),
        None => (None, -1),
    };
    Some(Frame {
        class: class.to_string(),
        method: method.to_string(),
        file,
        line,
    })
}

/// javac's errors as Maven prints them, after `COMPILATION ERROR :`. `None` when the build did
/// not fail on compilation.
pub fn compile_failure(log: &str, root: &Path) -> Option<CompileFailure> {
    let mut lines = log
        .lines()
        .skip_while(|l| !l.contains("COMPILATION ERROR"))
        .skip(1);
    let root = format!("{}/", root.display());
    let mut errors: Vec<Vec<String>> = Vec::new();
    for line in lines.by_ref() {
        if let Some(rest) = line.strip_prefix("[ERROR] ") {
            errors.push(vec![maven_diagnostic(rest, &root)]);
        } else if line.starts_with("[INFO] ")
            && (line.trim_end().ends_with(" error") || line.trim_end().ends_with(" errors"))
        {
            break;
        } else if line.starts_with('[') {
            continue;
        } else if let Some(error) = errors.last_mut() {
            error.push(line.to_string());
        }
    }
    if errors.is_empty() {
        return None;
    }
    let step = if log
        .lines()
        .any(|l| l.contains("Failed to execute goal") && l.contains(":testCompile "))
    {
        Step::Test
    } else {
        Step::Main
    };
    Some(CompileFailure { step, errors })
}

/// `/p/src/A.java:[21,35] cannot find symbol` -> `src/A.java:21: error: cannot find symbol`.
fn maven_diagnostic(text: &str, root: &str) -> String {
    let text = text.strip_prefix(root).unwrap_or(text);
    if let Some((file, rest)) = text.split_once(":[")
        && let Some((position, message)) = rest.split_once("] ")
    {
        let line = position.split(',').next().unwrap_or(position);
        return format!("{file}:{line}: error: {message}");
    }
    text.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "\
Apache Maven 3.9.16 (2bdd9fddda4b155ebf8000e807eb73fd829a51d5)
Java version: 21.0.13.1, vendor: Eclipse Adoptium, runtime: /jdk/Contents/Home
[INFO] --- clean:3.2.0:clean (default-clean) @ app ---
[INFO] --- compiler:3.14.1:compile (default-compile) @ app ---
[DEBUG] Classpath:
[DEBUG]  /p/target/classes
[DEBUG]  /m2/lombok.jar
[DEBUG] Source roots:
[DEBUG]  /p/src/main/java
[DEBUG] Command line options:
[DEBUG] -d /p/target/classes -classpath /p/target/classes:/m2/lombok.jar: -sourcepath /p/src/main/java: -s /p/target/generated-sources/annotations -processorpath /m2/lombok.jar: -g -parameters --release 17 -encoding UTF-8
[INFO] Compiling 4 source files with javac [debug parameters release 17] to target/classes
[INFO] --- maven-surefire-plugin:2.22.2:test (default-test) @ app ---
[ERROR] something broke
";

    #[test]
    fn reads_the_debug_log() {
        let log = parse_debug_log(LOG);
        assert_eq!(log.java_runtime, Some(PathBuf::from("/jdk/Contents/Home")));
        let labels: Vec<String> = log.mojos.iter().map(Mojo::label).collect();
        assert_eq!(
            labels,
            [
                "clean:clean (default-clean)",
                "compiler:compile (default-compile)",
                "surefire:test (default-test)"
            ]
        );
        let compile = &log.compiles["default-compile"];
        assert_eq!(
            compile.classpath,
            [
                PathBuf::from("/p/target/classes"),
                PathBuf::from("/m2/lombok.jar")
            ]
        );
        assert_eq!(compile.source_roots, [PathBuf::from("/p/src/main/java")]);
        assert_eq!(
            option_value(&compile.options, &["-d"]),
            Some("/p/target/classes")
        );
        assert_eq!(
            portable_options(&compile.options),
            [
                "-processorpath",
                "/m2/lombok.jar:",
                "-g",
                "-parameters",
                "--release",
                "17",
                "-encoding",
                "UTF-8"
            ]
        );
        assert_eq!(log.errors, ["[ERROR] something broke"]);
    }

    #[test]
    fn keeps_values_with_spaces_together() {
        assert_eq!(
            split_options(
                "-d /Users/Jane Doe/p/target/classes -g -processorpath /Users/Jane Doe/.m2/l.jar: -parameters"
            ),
            [
                "-d",
                "/Users/Jane Doe/p/target/classes",
                "-g",
                "-processorpath",
                "/Users/Jane Doe/.m2/l.jar:",
                "-parameters"
            ]
        );
    }

    #[test]
    fn reads_the_effective_pom() {
        let xml = r#"<?xml version="1.0"?>
<project xmlns="http://maven.apache.org/POM/4.0.0">
  <packaging>jar</packaging>
  <properties><maven.compiler.release>17</maven.compiler.release><argLine>-Xmx1g</argLine></properties>
  <build>
    <directory>/p/target</directory>
    <resources><resource><directory>/p/src/main/resources</directory></resource></resources>
    <testResources><testResource><directory>/p/src/test/resources</directory></testResource></testResources>
    <plugins>
      <plugin><artifactId>maven-surefire-plugin</artifactId>
        <configuration><trimStackTrace>false</trimStackTrace></configuration>
        <executions><execution><id>default-test</id><configuration><argLine>-ea</argLine></configuration></execution></executions>
      </plugin>
      <plugin><artifactId>maven-compiler-plugin</artifactId><configuration><parameters>true</parameters></configuration></plugin>
    </plugins>
  </build>
</project>"#;
        let pom = parse_effective_pom(xml).unwrap();
        assert_eq!(pom.packaging, "jar");
        assert_eq!(pom.properties["argLine"], "-Xmx1g");
        assert_eq!(pom.build_dir, Some(PathBuf::from("/p/target")));
        assert_eq!(
            pom.resource_dirs,
            [
                PathBuf::from("/p/src/main/resources"),
                PathBuf::from("/p/src/test/resources")
            ]
        );
        assert_eq!(pom.surefire_config, ["trimStackTrace", "argLine"]);
        assert_eq!(pom.surefire_values["argLine"], "-ea");
        assert_eq!(pom.compiler_config, ["parameters"]);
    }

    #[test]
    fn rejects_multi_module_effective_poms() {
        assert!(parse_effective_pom("<projects><project/></projects>").is_err());
    }

    #[test]
    fn reads_surefire_failures() {
        let xml = r#"<testsuite><testcase name="roundsHalfEven(String, String)[3]" classname="a.MoneyTest">
<failure message="expected: &lt;2.12&gt; but was: &lt;2.13&gt;" type="org.opentest4j.AssertionFailedError">org.opentest4j.AssertionFailedError: expected: &lt;2.12&gt; but was: &lt;2.13&gt;
	at org.junit.jupiter.api.AssertionUtils.fail(AssertionUtils.java:151)
	at a.MoneyTest.roundsHalfEven(MoneyTest.java:29)
	at java.base/java.lang.reflect.Method.invoke(Method.java:580)
</failure></testcase>
<testcase name="wraps" classname="a.MoneyTest"><error message="boom" type="java.lang.IllegalStateException">java.lang.IllegalStateException: boom
	at a.Money.of(Money.java:12)
Caused by: java.io.IOException: disk full
	at a.Disk.write(Disk.java:3)
</error></testcase>
<testcase name="skipped" classname="a.MoneyTest"><skipped/></testcase></testsuite>"#;
        let doc = Document::parse(xml).unwrap();
        let cases: Vec<TestResult> = doc
            .descendants()
            .filter(|n| n.has_tag_name("testcase"))
            .map(surefire_case)
            .collect();
        assert_eq!(cases[0].method.as_deref(), Some("roundsHalfEven"));
        assert!(cases[0].id.ends_with("[test-template-invocation:#3]"));
        let failure = cases[0].failure.as_ref().unwrap();
        assert!(failure.assertion);
        assert_eq!(
            failure.message.as_deref(),
            Some("expected: <2.12> but was: <2.13>")
        );
        assert_eq!(failure.frames[1].class, "a.MoneyTest");
        assert_eq!(failure.frames[1].line, 29);
        assert_eq!(failure.frames[2].class, "java.lang.reflect.Method");
        let error = cases[1].failure.as_ref().unwrap();
        assert!(!error.assertion);
        assert_eq!(error.frames.len(), 1);
        assert_eq!(error.cause.as_ref().unwrap().kind, "java.io.IOException");
        assert_eq!(cases[2].status, Status::Skipped);
    }

    #[test]
    fn reads_compile_errors_from_the_maven_log() {
        let log = "\
[INFO] Compiling 4 source files with javac [debug parameters release 17] to target/classes
[INFO] -------------------------------------------------------------
[ERROR] COMPILATION ERROR : 
[INFO] -------------------------------------------------------------
[ERROR] /p/src/main/java/a/Money.java:[21,35] cannot find symbol
  symbol:   variable amnt
  location: variable other of type a.Money
[INFO] 1 error
[INFO] -------------------------------------------------------------
[ERROR] Failed to execute goal org.apache.maven.plugins:maven-compiler-plugin:3.14.1:compile (default-compile) on project x
";
        let failure = compile_failure(log, Path::new("/p")).unwrap();
        assert_eq!(failure.step, Step::Main);
        assert_eq!(
            failure.errors,
            [vec![
                "src/main/java/a/Money.java:21: error: cannot find symbol".to_string(),
                "  symbol:   variable amnt".to_string(),
                "  location: variable other of type a.Money".to_string(),
            ]]
        );
        assert!(compile_failure("[INFO] BUILD SUCCESS", Path::new("/p")).is_none());
    }
}
