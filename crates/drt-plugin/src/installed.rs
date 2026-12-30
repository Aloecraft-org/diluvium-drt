//! Where a wired plugin's manifest comes from: the file a config names, or
//! the plugin installed beside `drt`, asked for its own.
//!
//! # Surface
//!
//! Entry points: [`manifest_of`], what a `plugins` entry is read with;
//! [`beside`], where a plugin's program is looked for.
//!
//! Configurable values: [`PREFIX`], how a plugin's program is named.
//!
//! Fan-out: none.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::plugin::MANIFEST_FLAG;

/// A plugin's program is this and its family: `drt-plugin-cloudflare`.
pub const PREFIX: &str = "drt-plugin-";

/// The manifest for `family`: `named` read as a file, or, when it is empty,
/// what the plugin beside the running program prints. The refusal says
/// which was tried.
pub fn manifest_of(family: &str, named: &str) -> Result<Vec<u8>, String> {
    if !named.is_empty() {
        return std::fs::read(named).map_err(|e| {
            format!("the plugin '{family}' names the manifest '{named}', which cannot be read: {e}")
        });
    }
    let here = std::env::current_exe().map_err(|e| {
        format!("the plugin '{family}' names no manifest, and where drt is cannot be told: {e}")
    })?;
    let program = beside(&here, family).ok_or_else(|| {
        format!(
            "the plugin '{family}' names no manifest, and there is no {PREFIX}{family} beside {}; \
             `install.sh --plugin {family}` puts one there",
            here.display()
        )
    })?;
    ask(&program).map_err(|e| format!("the plugin '{family}' at '{}': {e}", program.display()))
}

/// The program for `family` in the directory `exe` is in. An installed
/// `drt` is a link into its release's directory, and the plugin that came
/// with that release is the one meant, so the link is followed first.
pub fn beside(exe: &Path, family: &str) -> Option<PathBuf> {
    // A family is a config's key: it names a program here, never a path.
    if family.is_empty() || family.contains(['/', '\\']) {
        return None;
    }
    let file = format!("{PREFIX}{family}{}", std::env::consts::EXE_SUFFIX);
    let real = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let program = |exe: &Path| Some(exe.parent()?.join(&file)).filter(|p| p.is_file());
    program(&real).or_else(|| program(exe))
}

// depth: asking the program

fn ask(program: &Path) -> Result<Vec<u8>, String> {
    let out = Command::new(program)
        .arg(MANIFEST_FLAG)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot be started: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "gave no manifest ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_is_found_beside_the_program_and_nowhere_else() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("drt");
        assert_eq!(beside(&exe, "greet"), None);
        let plugin = dir
            .path()
            .join(format!("drt-plugin-greet{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&plugin, "").unwrap();
        assert_eq!(beside(&exe, "greet"), Some(plugin));
        for not_a_name in ["", "../greet", "/greet", "a\\b"] {
            assert_eq!(beside(&exe, not_a_name), None, "{not_a_name}");
        }
    }

    /// `install.sh` links `bin/drt` into the release in use.
    #[cfg(unix)]
    #[test]
    fn a_linked_program_uses_the_plugin_of_its_own_release() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for d in ["bin", "v1"] {
            std::fs::create_dir(root.join(d)).unwrap();
        }
        std::fs::write(root.join("v1/drt"), "").unwrap();
        std::fs::write(root.join("v1/drt-plugin-greet"), "").unwrap();
        std::fs::write(root.join("bin/drt-plugin-greet"), "").unwrap();
        std::os::unix::fs::symlink("../v1/drt", root.join("bin/drt")).unwrap();
        assert_eq!(
            beside(&root.join("bin/drt"), "greet"),
            Some(root.join("v1/drt-plugin-greet"))
        );
    }

    #[test]
    fn a_refusal_says_what_was_looked_for() {
        let e = manifest_of("no-such", "").unwrap_err();
        assert!(e.contains("drt-plugin-no-such"), "{e}");
        let e = manifest_of("greet", "/not/here.json").unwrap_err();
        assert!(e.contains("/not/here.json"), "{e}");
    }
}
