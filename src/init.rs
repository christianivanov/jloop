//! `jloop init`: check the project is in scope, learn from Maven how it builds and tests, run
//! everything once with jloop and compare the result with Maven's.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use walkdir::WalkDir;

use crate::compile;
use crate::jdk::{self, Jdk};
use crate::maven::{self, CompileDebug, DebugLog};
use crate::report;
use crate::run::{RunResult, Status};
use crate::state::{self, Config, JavacStep, Paths, Step};
use crate::test;
use crate::{NAME, exit};

/// Goals that may run during `mvn test`. Any other plugin might change the result in ways jloop
/// cannot reproduce.
const KNOWN_MOJOS: &[(&str, &str, &str)] = &[
    ("clean", "clean", "default-clean"),
    ("resources", "resources", "default-resources"),
    ("resources", "testResources", "default-testResources"),
    ("compiler", "compile", "default-compile"),
    ("compiler", "testCompile", "default-testCompile"),
    ("surefire", "test", "default-test"),
];

/// Surefire settings that only change reporting, not which tests run or how.
const HARMLESS_SUREFIRE_CONFIG: &[&str] = &[
    "redirectTestOutputToFile",
    "trimStackTrace",
    "reportFormat",
    "useFile",
    "printSummary",
    "reportsDirectory",
    "disableXmlReport",
    "statelessTestsetReporter",
    "consoleOutputReporter",
    "statelessTestsetInfoReporter",
    "failIfNoTests",
];

/// Properties Surefire reads by itself, even when the pom does not configure the plugin.
const SUREFIRE_PROPERTIES: &[&str] = &[
    "argLine",
    "test",
    "groups",
    "excludedGroups",
    "skipTests",
    "maven.test.skip",
    "forkCount",
    "reuseForks",
    "parallel",
    "threadCount",
    "jvm",
    "enableAssertions",
];

/// Compiler settings that change which files compile or which compiler runs.
const UNSUPPORTED_COMPILER_CONFIG: &[&str] = &[
    "includes",
    "excludes",
    "testIncludes",
    "testExcludes",
    "compilerId",
    "executable",
    "compilerVersion",
    "skipMain",
    "skip",
    "multiReleaseOutput",
];

pub fn run(root: &Path) -> Result<u8> {
    let paths = Paths::new(root);
    check_layout(root)?;
    let _lock = state::lock(&paths)?;
    reset(&paths)?;
    let jdk = jdk::detect()?;
    let mvn = maven::find(root)?;
    let maven_dir = paths.maven();
    fs::create_dir_all(&maven_dir)?;

    // 1. A green build with Maven, with -X to see the exact javac options. `clean` makes Maven
    //    compile everything: when it has nothing to compile it prints no options.
    let test_log = maven_dir.join("test.log");
    eprintln!(
        "{NAME}: running `{} -X clean test` (log: {})...",
        mvn_name(&mvn),
        paths.rel(&test_log)
    );
    let started = Instant::now();
    let green = maven::run(&mvn, root, &["-X", "clean", "test"], &test_log)?;
    let maven_time = started.elapsed();
    let debug = maven::parse_debug_log(&fs::read_to_string(&test_log)?);
    if !green {
        let mut message = format!("`mvn test` fails: {NAME} needs a green build to start from");
        for line in debug.errors.iter().take(8) {
            message.push_str(&format!(
                "\n  {}",
                line.chars().take(200).collect::<String>()
            ));
        }
        message.push_str(&format!("\n  Maven log: {}", paths.rel(&test_log)));
        bail!(message);
    }

    // 2-5. Everything jloop needs to know, from that build.
    let mut config = learn(&paths, &jdk, &mvn, &debug)?;
    state::save_config(&paths, &config)?;

    // 6. Everything once with jloop, compared with what Surefire reported.
    eprintln!("{NAME}: compiling and running every test without Maven...");
    let start = Instant::now();
    let mut log = state::new_log(&paths, "init")?;
    let outcome = test::execute(
        &paths,
        &config,
        &jdk,
        &mut log,
        start,
        Some(&format!("`{NAME} init` runs every test")),
    )?;
    let maven_counts = maven::read_surefire_reports(&config.reports_dir)?;
    let maven_total: usize = maven_counts.values().map(|c| c.0).sum();
    match (&outcome.run, &outcome.compile_error) {
        (Some(result), _) => {
            if let Some(difference) = compare(&maven_counts, result) {
                config.maven_only.push(difference);
            }
        }
        (None, Some(error)) => config.maven_only.push(format!(
            "{NAME} cannot compile what Maven compiles: {error}"
        )),
        (None, None) => config
            .maven_only
            .push("the test JVM stopped before the tests finished".to_string()),
    }
    state::save_config(&paths, &config)?;

    // 7. Tell the agents, unless only Maven will do.
    let mut lines = Vec::new();
    if config.maven_only.is_empty() {
        let counts = report::Counts::of(
            &outcome
                .run
                .as_ref()
                .map(|r| r.results.clone())
                .unwrap_or_default(),
        );
        lines.push(format!(
            "OK {NAME} and Maven ran the same {maven_total} tests ({}): use `{NAME} test` from now on",
            counts.describe()
        ));
        lines.push(format!(
            "  mvn -X clean test: {}, {NAME} test --all: {}",
            report::seconds(maven_time),
            report::seconds(start.elapsed())
        ));
        lines.extend(update_gitignore(root)?);
        lines.extend(update_agent_files(root)?);
        report::print(&lines);
        Ok(exit::OK)
    } else {
        lines.push(
            "WARNING only Maven can run this project's tests faithfully, because:".to_string(),
        );
        for reason in config.maven_only.iter().take(report::MAX_LINES - 4) {
            lines.push(format!("  - {reason}"));
        }
        lines.push(format!(
            "  `{NAME} test` will run `mvn test` and summarise it"
        ));
        lines.extend(update_gitignore(root)?);
        lines.extend(update_agent_files(root)?);
        lines.push(report::log_line());
        lines.truncate(report::MAX_LINES);
        report::print(&lines);
        Ok(exit::OK)
    }
}

/// Learns from a green `mvn -X clean test` how this project builds and tests: javac options and
/// classpaths, the test classpath, resources, the launcher, and what jloop cannot reproduce.
/// Used by `init` and again by the Maven fallback once Maven passes.
pub fn learn(paths: &Paths, jdk: &Jdk, mvn: &Path, debug: &DebugLog) -> Result<Config> {
    let root = paths.root.as_path();
    let maven_dir = paths.maven();
    fs::create_dir_all(&maven_dir)?;
    match &debug.java_runtime {
        Some(runtime) if !jdk::same_dir(runtime, &jdk.home) => bail!(
            "Maven runs on the JDK in {} but {NAME} found {}: set JAVA_HOME so both use the same one",
            runtime.display(),
            jdk.home.display()
        ),
        _ => {}
    }

    // The test classpath and the effective POM.
    let classpath_file = maven_dir.join("test-classpath.txt");
    let pom_file = maven_dir.join("effective-pom.xml");
    eprintln!("{NAME}: reading the classpath and the effective POM...");
    let setup_log = maven_dir.join("setup.log");
    let ok = maven::run(
        mvn,
        root,
        &[
            "dependency:build-classpath",
            &format!("-Dmdep.outputFile={}", classpath_file.display()),
            "help:effective-pom",
            &format!("-Doutput={}", pom_file.display()),
        ],
        &setup_log,
    )?;
    if !ok {
        bail!(
            "Maven could not give the classpath or the effective POM (log: {})",
            paths.rel(&setup_log)
        );
    }
    let test_dependencies = maven::read_classpath_file(&classpath_file)?;
    let pom = maven::parse_effective_pom(&fs::read_to_string(&pom_file)?)?;
    if pom.packaging == "pom" || pom.modules > 0 {
        bail!("multi-module projects are not supported yet");
    }

    // Scope and the configuration jloop cannot reproduce.
    let mut maven_only = Vec::new();
    for mojo in &debug.mojos {
        let known = KNOWN_MOJOS
            .iter()
            .any(|(p, g, e)| mojo.plugin == *p && mojo.goal == *g && mojo.execution == *e);
        if !known {
            maven_only.push(format!("`{}` runs during mvn test", mojo.label()));
        }
    }
    for key in &pom.surefire_config {
        if !HARMLESS_SUREFIRE_CONFIG.contains(&key.as_str()) {
            maven_only.push(format!("maven-surefire-plugin sets <{key}>"));
        }
    }
    for key in pom.properties.keys() {
        if SUREFIRE_PROPERTIES.contains(&key.as_str()) || key.starts_with("surefire.") {
            maven_only.push(format!(
                "the property `{key}` changes how Surefire runs the tests"
            ));
        }
    }
    for key in &pom.compiler_config {
        if UNSUPPORTED_COMPILER_CONFIG.contains(&key.as_str()) {
            maven_only.push(format!("maven-compiler-plugin sets <{key}>"));
        }
    }
    let junit = junit_platform(&test_dependencies)?;

    let build_dir = pom.build_dir.clone().unwrap_or_else(|| root.join("target"));
    let main_debug = compile_debug(debug, "default-compile", root, "src/main/java")?;
    let test_debug = compile_debug(debug, "default-testCompile", root, "src/test/java")?;
    let main_out = output_dir(&main_debug, &build_dir.join("classes"));
    let test_out = output_dir(&test_debug, &build_dir.join("test-classes"));
    for (debug, step) in [(&main_debug, Step::Main), (&test_debug, Step::Test)] {
        check_java_release(&debug.options, jdk)?;
        for source_root in &debug.source_roots {
            if source_root.starts_with(&build_dir) {
                maven_only.push(format!(
                    "a plugin generates {} sources in {}",
                    step.name(),
                    paths.rel(source_root)
                ));
            }
        }
        for option in &debug.options {
            if ["--module-path", "-p", "--module-source-path"].contains(&option.as_str())
                || option.starts_with("-Xplugin")
            {
                maven_only.push(format!("javac option {option} is not supported"));
            }
        }
    }
    let map = |cp: &[PathBuf]| -> Vec<PathBuf> {
        cp.iter()
            .map(|entry| {
                if *entry == main_out {
                    paths.classes(Step::Main)
                } else if *entry == test_out {
                    paths.classes(Step::Test)
                } else {
                    entry.clone()
                }
            })
            .collect()
    };
    let main = JavacStep {
        source_roots: main_debug.source_roots.clone(),
        classpath: map(&main_debug.classpath),
        options: maven::portable_options(&main_debug.options),
    };
    let test = JavacStep {
        source_roots: test_debug.source_roots.clone(),
        classpath: map(&test_debug.classpath),
        options: maven::portable_options(&test_debug.options),
    };

    // Resources as Maven processed them (filtering included): everything but classes.
    let resources = paths.dir.join("resources");
    if resources.exists() {
        fs::remove_dir_all(&resources)?;
    }
    copy_resources(&main_out, &paths.resources(Step::Main))?;
    copy_resources(&test_out, &paths.resources(Step::Test))?;

    // junit-platform-launcher in the same version as the project's junit-platform-engine.
    let launcher = match junit.launcher {
        Some(_) => None,
        None => Some(download_launcher(mvn, paths, &junit.version)?),
    };

    let reports_dir = pom
        .surefire_values
        .get("reportsDirectory")
        .map(|d| root.join(d))
        .unwrap_or_else(|| build_dir.join("surefire-reports"));
    let resource_dirs: Vec<PathBuf> = pom.resource_dirs.iter().map(|d| root.join(d)).collect();
    Ok(Config {
        format: state::format(),
        maven: mvn.to_path_buf(),
        jdk_home: jdk.home.clone(),
        jdk_fingerprint: jdk.fingerprint.clone(),
        main,
        test,
        test_dependencies,
        launcher,
        junit_platform_version: junit.version,
        inputs: state::fingerprint_inputs(root, &resource_dirs)?,
        resource_dirs,
        maven_main_out: main_out,
        maven_test_out: test_out,
        reports_dir,
        maven_only,
    })
}

fn mvn_name(mvn: &Path) -> String {
    if mvn.file_name().is_some_and(|n| n == "mvnw") {
        "./mvnw".into()
    } else {
        "mvn".into()
    }
}

/// What can be checked before running Maven.
fn check_layout(root: &Path) -> Result<()> {
    if cfg!(windows) {
        bail!("Windows is not supported yet");
    }
    let pom = root.join("pom.xml");
    if !pom.is_file() {
        if root.join("build.gradle").exists() || root.join("build.gradle.kts").exists() {
            bail!("Gradle projects are not supported yet");
        }
        bail!("no pom.xml here: run {NAME} from the root folder of a Maven project");
    }
    let text = fs::read_to_string(&pom)?;
    let doc = roxmltree::Document::parse(&text).context("cannot read pom.xml")?;
    let project = doc.root_element();
    let has = |name: &str| {
        project
            .children()
            .any(|n| n.is_element() && n.tag_name().name() == name)
    };
    let packaging = project
        .children()
        .find(|n| n.tag_name().name() == "packaging")
        .and_then(|n| n.text())
        .map(str::trim);
    if has("modules") || packaging == Some("pom") {
        bail!("multi-module projects are not supported yet");
    }
    let mut problems = Vec::new();
    for set in ["main", "test"] {
        for lang in ["kotlin", "groovy", "scala"] {
            if root.join("src").join(set).join(lang).is_dir() {
                problems.push(format!(
                    "{lang} sources (src/{set}/{lang}) are not supported yet"
                ));
            }
        }
        if root
            .join("src")
            .join(set)
            .join("java")
            .join("module-info.java")
            .exists()
        {
            problems.push(format!(
                "Java modules (src/{set}/java/module-info.java) are not supported yet"
            ));
        }
    }
    if !problems.is_empty() {
        bail!(
            "this project is outside what {NAME} supports:\n  - {}",
            problems.join("\n  - ")
        );
    }
    Ok(())
}

/// Empties `.jloop/` but keeps the lock file, which this process holds.
fn reset(paths: &Paths) -> Result<()> {
    for entry in fs::read_dir(&paths.dir)? {
        let path = entry?.path();
        if path == paths.lock() {
            continue;
        }
        if path.is_dir() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// The javac setup of one compiler execution. When Maven had no sources to compile there is no
/// setup, which is fine only if there really are no sources.
fn compile_debug(
    debug: &DebugLog,
    execution: &str,
    root: &Path,
    default_root: &str,
) -> Result<CompileDebug> {
    if let Some(found) = debug.compiles.get(execution) {
        return Ok(found.clone());
    }
    let default = root.join(default_root);
    if compile::java_sources(std::slice::from_ref(&default))?.is_empty() {
        return Ok(CompileDebug {
            source_roots: vec![default],
            ..CompileDebug::default()
        });
    }
    bail!(
        "cannot read the javac options of `{execution}` in Maven's debug log (.{NAME}/maven/test.log): \
         this Maven setup is not supported yet"
    )
}

fn output_dir(debug: &CompileDebug, default: &Path) -> PathBuf {
    maven::option_value(&debug.options, &["-d"])
        .map(PathBuf::from)
        .unwrap_or_else(|| default.to_path_buf())
}

fn check_java_release(options: &[String], jdk: &Jdk) -> Result<()> {
    let level = maven::option_value(options, &["--release", "-release"])
        .or_else(|| maven::option_value(options, &["-target", "--target"]))
        .or_else(|| maven::option_value(options, &["-source", "--source"]))
        .unwrap_or(&jdk.version);
    if jdk::feature_version(level) < 17 {
        bail!("the project compiles for Java {level}: {NAME} supports Java 17 or later");
    }
    Ok(())
}

fn copy_resources(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    if !from.is_dir() {
        return Ok(());
    }
    for entry in WalkDir::new(from) {
        let entry = entry?;
        if !entry.file_type().is_file() || entry.path().extension().is_some_and(|e| e == "class") {
            continue;
        }
        let target = to.join(entry.path().strip_prefix(from)?);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::copy(entry.path(), &target)?;
    }
    Ok(())
}

struct JunitPlatform {
    version: String,
    launcher: Option<PathBuf>,
}

/// `.../<artifactId>/<version>/<artifactId>-<version>.jar` in a Maven repository.
fn artifact(path: &Path) -> Option<(String, String)> {
    let version = path.parent()?.file_name()?.to_str()?;
    let id = path.parent()?.parent()?.file_name()?.to_str()?;
    let file = path.file_name()?.to_str()?;
    file.starts_with(&format!("{id}-{version}"))
        .then(|| (id.to_string(), version.to_string()))
}

fn junit_platform(classpath: &[PathBuf]) -> Result<JunitPlatform> {
    let artifacts: Vec<(String, String, &PathBuf)> = classpath
        .iter()
        .filter_map(|p| artifact(p).map(|(id, v)| (id, v, p)))
        .collect();
    let find = |id: &str| artifacts.iter().find(|(a, _, _)| a == id);
    if find("testng").is_some() {
        bail!("TestNG is not supported yet: {NAME} runs JUnit 5 and 6 tests");
    }
    let Some((_, version, _)) = find("junit-platform-engine") else {
        if find("junit").is_some() {
            bail!(
                "JUnit 4 is supported only through the JUnit Vintage engine (junit-vintage-engine)"
            );
        }
        bail!("no JUnit Platform on the test classpath: {NAME} runs JUnit 5 and 6 tests");
    };
    if find("junit").is_some() && find("junit-vintage-engine").is_none() {
        bail!(
            "JUnit 4 is on the test classpath without the JUnit Vintage engine: those tests would not run"
        );
    }
    let launcher = find("junit-platform-launcher")
        .filter(|(_, v, _)| v == version)
        .map(|(_, _, p)| (*p).clone());
    Ok(JunitPlatform {
        version: version.clone(),
        launcher,
    })
}

fn download_launcher(mvn: &Path, paths: &Paths, version: &str) -> Result<PathBuf> {
    let lib = paths.runner().join("lib");
    fs::create_dir_all(&lib)?;
    eprintln!("{NAME}: getting junit-platform-launcher {version} with Maven...");
    let log = paths.maven().join("launcher.log");
    let ok = maven::run(
        mvn,
        &paths.root,
        &[
            "dependency:copy",
            &format!("-Dartifact=org.junit.platform:junit-platform-launcher:{version}"),
            &format!("-DoutputDirectory={}", lib.display()),
        ],
        &log,
    )?;
    let jar = lib.join(format!("junit-platform-launcher-{version}.jar"));
    if !ok || !jar.is_file() {
        bail!(
            "Maven could not get junit-platform-launcher {version} (log: {})",
            paths.rel(&log)
        );
    }
    Ok(jar)
}

/// The first difference between Surefire's reports and jloop's run, per test class.
fn compare(maven: &maven::ReportCounts, run: &RunResult) -> Option<String> {
    let mut jloop: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    for result in &run.results {
        let class = result.class.clone().unwrap_or_default();
        if !result.test {
            if result.status == Status::Failed {
                return Some(format!("{class} fails with {NAME} before its tests run"));
            }
            continue;
        }
        let entry = jloop.entry(class).or_default();
        entry.0 += 1;
        if matches!(result.status, Status::Skipped | Status::Aborted) {
            entry.1 += 1;
        }
        if result.status == Status::Failed {
            entry.2 += 1;
        }
    }
    let total = |counts: &BTreeMap<String, (usize, usize, usize)>| {
        counts.values().map(|c| c.0).sum::<usize>()
    };
    let classes: std::collections::BTreeSet<&String> = maven.keys().chain(jloop.keys()).collect();
    for class in classes {
        let m = maven.get(class).copied().unwrap_or_default();
        let j = jloop.get(class).copied().unwrap_or_default();
        if m != j {
            return Some(format!(
                "results differ from Maven's (Maven ran {} tests, {NAME} {}); first in {class}: \
                 Maven {} run/{} skipped/{} failed, {NAME} {} run/{} skipped/{} failed",
                total(maven),
                total(&jloop),
                m.0,
                m.1,
                m.2,
                j.0,
                j.1,
                j.2
            ));
        }
    }
    None
}

fn update_gitignore(root: &Path) -> Result<Vec<String>> {
    let path = root.join(".gitignore");
    let entry = format!(".{NAME}/");
    let text = fs::read_to_string(&path).unwrap_or_default();
    let present = text.lines().map(str::trim).any(|l| {
        [
            entry.as_str(),
            &format!("/.{NAME}/"),
            &format!(".{NAME}"),
            &format!("/.{NAME}"),
        ]
        .contains(&l)
    });
    if present {
        return Ok(vec![]);
    }
    let mut new = text.clone();
    if !new.is_empty() && !new.ends_with('\n') {
        new.push('\n');
    }
    new.push_str(&entry);
    new.push('\n');
    fs::write(&path, new).context("cannot update .gitignore")?;
    Ok(vec![format!("  added .{NAME}/ to .gitignore")])
}

pub fn agent_block() -> String {
    format!(
        "<!-- {NAME}:start -->\n\
         To check Java changes, run `{NAME} test` instead of `mvn test`.\n\
         Run `mvn verify` once before finishing the task.\n\
         <!-- {NAME}:end -->\n"
    )
}

/// Adds or refreshes the block in CLAUDE.md and AGENTS.md; creates CLAUDE.md if neither exists.
fn update_agent_files(root: &Path) -> Result<Vec<String>> {
    let mut files: Vec<PathBuf> = ["CLAUDE.md", "AGENTS.md"]
        .iter()
        .map(|f| root.join(f))
        .filter(|p| p.is_file())
        .collect();
    if files.is_empty() {
        files.push(root.join("CLAUDE.md"));
    }
    let mut lines = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let new = with_agent_block(&text);
        if new != text {
            fs::write(&file, &new).with_context(|| format!("cannot update {}", file.display()))?;
            lines.push(format!(
                "  updated {}",
                file.file_name().unwrap().to_string_lossy()
            ));
        }
    }
    Ok(lines)
}

pub fn with_agent_block(text: &str) -> String {
    let block = agent_block();
    let start = format!("<!-- {NAME}:start -->");
    let end = format!("<!-- {NAME}:end -->");
    if let (Some(s), Some(e)) = (text.find(&start), text.find(&end))
        && s < e
    {
        let mut after = &text[e + end.len()..];
        after = after.strip_prefix('\n').unwrap_or(after);
        return format!("{}{block}{after}", &text[..s]);
    }
    if text.is_empty() {
        return block;
    }
    let separator = if text.ends_with("\n\n") {
        ""
    } else if text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    format!("{text}{separator}{block}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_block_is_added_once() {
        let once = with_agent_block("# Project\n");
        assert_eq!(once, format!("# Project\n\n{}", agent_block()));
        assert_eq!(with_agent_block(&once), once);
        assert_eq!(with_agent_block(""), agent_block());
    }

    #[test]
    fn agent_block_is_refreshed_in_place() {
        let old = format!("# P\n<!-- {NAME}:start -->\nold text\n<!-- {NAME}:end -->\nmore\n");
        assert_eq!(
            with_agent_block(&old),
            format!("# P\n{}more\n", agent_block())
        );
    }

    #[test]
    fn reads_maven_repository_paths() {
        let path = Path::new(
            "/m2/org/junit/platform/junit-platform-engine/1.14.5/junit-platform-engine-1.14.5.jar",
        );
        assert_eq!(
            artifact(path),
            Some(("junit-platform-engine".into(), "1.14.5".into()))
        );
        assert_eq!(artifact(Path::new("/lib/foo.jar")), None);
    }

    #[test]
    fn finds_the_junit_platform() {
        let cp = |names: &[&str]| -> Vec<PathBuf> {
            names
                .iter()
                .map(|n| {
                    let (id, v) = n.split_once(':').unwrap();
                    PathBuf::from(format!("/m2/x/{id}/{v}/{id}-{v}.jar"))
                })
                .collect()
        };
        let found = junit_platform(&cp(&[
            "junit-platform-engine:1.14.5",
            "junit-jupiter-engine:5.14.5",
        ]))
        .unwrap();
        assert_eq!(found.version, "1.14.5");
        assert!(found.launcher.is_none());
        let with_launcher = junit_platform(&cp(&[
            "junit-platform-engine:6.1.3",
            "junit-platform-launcher:6.1.3",
        ]))
        .unwrap();
        assert!(with_launcher.launcher.is_some());
        assert!(junit_platform(&cp(&["junit:4.13.2"])).is_err());
        assert!(junit_platform(&cp(&["junit:4.13.2", "junit-platform-engine:1.14.5"])).is_err());
        assert!(
            junit_platform(&cp(&[
                "junit:4.13.2",
                "junit-platform-engine:1.14.5",
                "junit-vintage-engine:5.14.5"
            ]))
            .is_ok()
        );
        assert!(junit_platform(&cp(&["testng:7.10.2", "junit-platform-engine:1.14.5"])).is_err());
    }
}
