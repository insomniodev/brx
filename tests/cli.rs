//! End-to-end tests that run the `brx` binary against temporary directories.

use std::fs;
use std::io;
use std::path::Path;
use std::process::Stdio;

use assert_cmd::Command;
use predicates::str::contains;
use serde_json::Value;
use tempfile::TempDir;

/// Create `files` (path, contents) under a fresh temporary directory.
fn fixture(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().unwrap();
    for (path, contents) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    dir
}

/// A `brx` command that runs in `dir`.
fn brx_cmd(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("brx").unwrap();
    cmd.current_dir(dir);
    cmd
}

/// Run `brx` with `args` in `dir` and parse its JSON output.
fn json(dir: &Path, args: &[&str]) -> Value {
    let output = brx_cmd(dir)
        .args(["--format", "json"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Make `path` unreadable, run `check`, then restore it so the fixture can be
/// deleted. `check` does not run for a user that permissions do not stop,
/// such as root.
#[cfg(unix)]
fn while_unreadable(path: &Path, is_readable: fn(&Path) -> bool, check: impl FnOnce()) {
    use std::os::unix::fs::PermissionsExt;

    let original = fs::metadata(path).unwrap().permissions();
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    let result = if is_readable(path) {
        eprintln!("skipped: this user can read files regardless of their mode");
        Ok(())
    } else {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(check))
    };
    fs::set_permissions(path, original).unwrap();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

/// The language names in the report, in ranked order.
fn names(report: &Value) -> Vec<&str> {
    report["languages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect()
}

#[test]
fn ranks_languages_by_lines() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("lib/a.py", "a = 1\nb = 2\nc = 3\n"),
        ("lib/b.py", "d = 4\n"),
    ]);
    let report = json(dir.path(), &["-l"]);
    assert_eq!(names(&report), ["Python", "Rust"]);
    assert_eq!(report["languages"][0]["files"], 2);
    assert_eq!(report["languages"][0]["lines"], 4);
    assert_eq!(report["languages"][0]["percent"], 80.0);
    assert_eq!(report["total"]["lines"], 5);
}

#[test]
fn counts_code_only() {
    let dir = fixture(&[
        ("app.ts", "export {};\n"),
        ("README.md", "# hi\n"),
        ("config.yaml", "a: 1\n"),
    ]);
    assert_eq!(names(&json(dir.path(), &[])), ["TypeScript"]);
}

#[test]
fn detects_scripts_by_shebang() {
    let dir = fixture(&[("deploy", "#!/usr/bin/env bash\necho hi\n")]);
    assert_eq!(names(&json(dir.path(), &[])), ["Shell"]);
}

#[test]
fn counts_unrecognized_files_separately() {
    let dir = fixture(&[
        ("main.c", "int main;\n"),
        ("LICENSE", "MIT\n"),
        ("logo.png", ""),
    ]);
    let report = json(dir.path(), &["-l"]);
    assert_eq!(names(&report), ["C"]);
    assert_eq!(report["unrecognized_files"], 2);
}

#[test]
fn skips_ignored_and_hidden_files() {
    let dir = fixture(&[
        (".gitignore", "build/\n"),
        ("src/main.rs", "fn main() {}\n"),
        ("build/gen.rs", "fn gen() {}\n"),
        (".hidden/tool.py", "pass\n"),
        (".git/hooks/pre-commit.sh", "exit 0\n"),
    ]);
    let report = json(dir.path(), &["-l"]);
    assert_eq!(names(&report), ["Rust"]);
    assert_eq!(report["total"]["files"], 1);
}

#[test]
fn scans_a_path_argument() {
    let dir = fixture(&[("sub/main.rs", "fn main() {}\n"), ("top.py", "pass\n")]);
    assert_eq!(names(&json(dir.path(), &["sub"])), ["Rust"]);
}

#[test]
fn prints_shares_by_default() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("a.py", "a = 1\nb = 2\nc = 3\n"),
        ("x.unknown", ""),
    ]);
    let output = brx_cmd(dir.path()).output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("Python   75.0%  █"));
    assert!(lines[1].starts_with("Rust     25.0%  █"));
}

#[test]
fn long_adds_files_and_lines_to_each_line() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("a.py", "a = 1\n"),
        ("b.py", "b = 2\nc = 3\n"),
    ]);
    for flag in ["-l", "--long"] {
        let output = brx_cmd(dir.path()).arg(flag).output().unwrap();
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).unwrap();
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(lines.len(), 2, "{stdout}");
        assert!(lines[0].starts_with("Python   75.0%  █"), "{stdout}");
        assert!(lines[0].ends_with("  2 files  3 lines"), "{stdout}");
        assert!(lines[1].starts_with("Rust     25.0%  █"), "{stdout}");
        assert!(lines[1].ends_with("  1 file   1 line"), "{stdout}");
    }
}

#[test]
fn format_picks_text_or_json() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    let text = brx_cmd(dir.path()).output().unwrap();
    for args in [
        &["-f", "text"][..],
        &["--format", "text"],
        &["--format=text"],
    ] {
        let output = brx_cmd(dir.path()).args(args).output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, text.stdout, "{args:?}");
    }
    for args in [
        &["-f", "json"][..],
        &["--format", "json"],
        &["--format=json"],
    ] {
        let output = brx_cmd(dir.path()).args(args).output().unwrap();
        assert!(output.status.success());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(names(&report), ["Rust"], "{args:?}");
    }
}

#[test]
fn rejects_an_unknown_format() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    brx_cmd(dir.path())
        .args(["--format", "yaml"])
        .assert()
        .failure()
        .stdout("")
        .stderr(contains("invalid value 'yaml'"));
}

#[test]
fn says_so_when_nothing_is_recognized() {
    let dir = fixture(&[("notes", "plain\n")]);
    brx_cmd(dir.path())
        .assert()
        .success()
        .stdout("No recognized source files.\n");
}

#[test]
fn json_has_the_documented_shapes() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("page.html", "<p>\n"),
        ("notes.md", "# hi\n"),
        ("logo.png", ""),
    ]);
    assert_eq!(
        json(dir.path(), &[]),
        serde_json::json!({
            "languages": [
                { "name": "HTML", "percent": 50.0 },
                { "name": "Rust", "percent": 50.0 }
            ]
        })
    );
    assert_eq!(
        json(dir.path(), &["-l"]),
        serde_json::json!({
            "languages": [
                {
                    "name": "HTML",
                    "kind": "markup",
                    "files": 1,
                    "lines": 1,
                    "bytes": 4,
                    "percent": 50.0
                },
                {
                    "name": "Rust",
                    "kind": "programming",
                    "files": 1,
                    "lines": 1,
                    "bytes": 13,
                    "percent": 50.0
                }
            ],
            "total": { "files": 2, "lines": 2, "bytes": 17 },
            "unrecognized_files": 1
        })
    );
}

#[test]
fn warns_about_an_ignore_rule_it_cannot_parse() {
    let dir = fixture(&[
        (".gitignore", "[z-a]\nbuild/\n"),
        ("main.rs", "fn main() {}\n"),
        ("build/gen.py", "pass\n"),
    ]);
    let output = brx_cmd(dir.path()).args(["-f", "json"]).output().unwrap();
    assert!(output.status.success());

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.starts_with("brx: warning: "), "{stderr}");
    assert!(stderr.contains(".gitignore"), "{stderr}");
    assert!(stderr.contains("[z-a]"), "{stderr}");
    assert_eq!(stderr.lines().count(), 1, "{stderr}");

    // The rules that do parse still apply.
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(names(&report), ["Rust"]);
}

#[cfg(unix)]
#[test]
fn recognizes_an_extension_in_a_name_that_is_not_utf8() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = fixture(&[]);
    let name = OsStr::from_bytes(b"bad\xFF.rs");
    if fs::write(dir.path().join(name), "fn main() {}\n").is_err() {
        eprintln!("skipped: this filesystem only accepts UTF-8 names");
        return;
    }
    let report = json(dir.path(), &["-l"]);
    assert_eq!(names(&report), ["Rust"]);
    assert_eq!(report["unrecognized_files"], 0);
}

#[cfg(unix)]
#[test]
fn warns_about_an_unreadable_file_and_reports_the_rest() {
    let dir = fixture(&[("main.rs", "fn main() {}\n"), ("secret.py", "pass\n")]);
    let can_open = |path: &Path| fs::File::open(path).is_ok();
    while_unreadable(&dir.path().join("secret.py"), can_open, || {
        let output = brx_cmd(dir.path()).args(["-f", "json"]).output().unwrap();
        assert!(output.status.success());

        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.starts_with("brx: warning: ./secret.py: "),
            "{stderr}"
        );
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(names(&report), ["Rust"]);
    });
}

#[cfg(unix)]
#[test]
fn warns_about_an_unreadable_subdirectory_and_reports_the_rest() {
    let dir = fixture(&[("main.rs", "fn main() {}\n"), ("locked/a.py", "pass\n")]);
    let can_list = |path: &Path| fs::read_dir(path).is_ok();
    while_unreadable(&dir.path().join("locked"), can_list, || {
        let output = brx_cmd(dir.path()).args(["-f", "json"]).output().unwrap();
        assert!(output.status.success());

        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.starts_with("brx: warning: ./locked: "), "{stderr}");
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(names(&report), ["Rust"]);
    });
}

#[cfg(unix)]
#[test]
fn fails_on_an_unreadable_directory() {
    let dir = fixture(&[("locked/main.rs", "fn main() {}\n")]);
    let can_list = |path: &Path| fs::read_dir(path).is_ok();
    while_unreadable(&dir.path().join("locked"), can_list, || {
        brx_cmd(dir.path())
            .args(["-f", "json", "locked"])
            .assert()
            .failure()
            .stdout("")
            .stderr(contains("brx: could not read locked: "));
    });
}

#[test]
fn a_closed_pipe_is_not_a_failure() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    let (reader, writer) = io::pipe().unwrap();
    drop(reader);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_brx"))
        .current_dir(dir.path())
        .stdin(Stdio::null())
        .stdout(writer)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
}

#[test]
fn fails_on_a_missing_directory() {
    let dir = fixture(&[]);
    brx_cmd(dir.path())
        .arg("missing")
        .assert()
        .failure()
        .stderr(contains("brx: missing is not a directory"));
}
