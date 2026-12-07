//! Finding the JDK. jloop must use the same one as Maven: JAVA_HOME if set, otherwise the `java`
//! on PATH (which is what the `mvn` script does too).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::NAME;

pub struct Jdk {
    pub home: PathBuf,
    /// JAVA_VERSION from the JDK's `release` file, e.g. `21.0.5`.
    pub version: String,
    /// Changes whenever the JDK does: its path plus its `release` file.
    pub fingerprint: String,
}

impl Jdk {
    pub fn java(&self) -> PathBuf {
        self.home.join("bin").join("java")
    }
    pub fn javac(&self) -> PathBuf {
        self.home.join("bin").join("javac")
    }
}

pub fn detect() -> Result<Jdk> {
    let home = match std::env::var_os("JAVA_HOME").filter(|h| !h.is_empty()) {
        Some(home) => PathBuf::from(home),
        None => home_from_path()?,
    };
    let home = home
        .canonicalize()
        .with_context(|| format!("the JDK folder {} does not exist", home.display()))?;
    let release = fs::read_to_string(home.join("release")).with_context(|| {
        format!(
            "{} does not look like a JDK: it has no `release` file",
            home.display()
        )
    })?;
    if !home.join("bin").join("javac").exists() {
        bail!("{} is a JRE, not a JDK: it has no javac", home.display());
    }
    let version = release_value(&release, "JAVA_VERSION").with_context(|| {
        format!(
            "cannot read the Java version from {}/release",
            home.display()
        )
    })?;
    let feature = feature_version(&version);
    if feature < 17 {
        bail!(
            "Java {version} is not supported: {NAME} needs Java 17 or later (JDK: {})",
            home.display()
        );
    }
    let fingerprint = blake3::hash(format!("{}\n{release}", home.display()).as_bytes())
        .to_hex()
        .to_string();
    Ok(Jdk {
        home,
        version,
        fingerprint,
    })
}

/// Asks the `java` on PATH where it lives. On macOS `/usr/bin/java` is only a launcher stub, so
/// following the symlink is not enough.
fn home_from_path() -> Result<PathBuf> {
    let output = Command::new("java")
        .args(["-XshowSettings:properties", "-version"])
        .output()
        .context("no JDK found: set JAVA_HOME or put `java` on the PATH")?;
    let text = String::from_utf8_lossy(&output.stderr);
    text.lines()
        .find_map(|line| line.trim().strip_prefix("java.home = ").map(PathBuf::from))
        .context("cannot tell where the `java` on the PATH is installed: set JAVA_HOME")
}

fn release_value(release: &str, key: &str) -> Option<String> {
    release.lines().find_map(|line| {
        let value = line.strip_prefix(key)?.strip_prefix('=')?;
        Some(value.trim().trim_matches('"').to_string())
    })
}

/// `21.0.5` gives 21, `1.8.0_412` gives 8, `25-loom` gives 25.
pub fn feature_version(version: &str) -> u32 {
    let mut parts = version
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty());
    match parts.next().and_then(|p| p.parse().ok()) {
        Some(1) => parts.next().and_then(|p| p.parse().ok()).unwrap_or(0),
        Some(n) => n,
        None => 0,
    }
}

/// True when two paths name the same folder.
pub fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_feature_versions() {
        assert_eq!(feature_version("21.0.5"), 21);
        assert_eq!(feature_version("1.8.0_412"), 8);
        assert_eq!(feature_version("25-loom"), 25);
        assert_eq!(feature_version("17"), 17);
        assert_eq!(feature_version(""), 0);
    }

    #[test]
    fn reads_release_values() {
        let release = "IMPLEMENTOR=\"Eclipse Adoptium\"\nJAVA_VERSION=\"21.0.13.1\"\n";
        assert_eq!(
            release_value(release, "JAVA_VERSION").as_deref(),
            Some("21.0.13.1")
        );
        assert_eq!(release_value(release, "OS_NAME"), None);
    }
}
