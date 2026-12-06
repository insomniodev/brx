//! End-to-end tests that run the `brx` binary against temporary directories.

use std::fs;
use std::io;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

/// A `brx` command that runs in `dir`, where git sees no repository above
/// `dir`, so that one around the temporary directory cannot add activity.
fn brx_cmd(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("brx").unwrap();
    cmd.current_dir(dir);
    // Git compares the ceiling with the resolved path it is searching from.
    let dir = dir.canonicalize().unwrap();
    cmd.env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap());
    cmd
}

/// Environment variables that point git at one repository whatever
/// directory it runs in, as `git rev-parse --local-env-vars` lists them.
const REPOSITORY_VARIABLES: [&str; 15] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];

/// Run `git` with `args` in `dir`, with an identity to commit as and no
/// other repository named by the environment. Commits it makes are dated
/// `days_ago`.
fn git(dir: &Path, args: &[&str], days_ago: u32) -> io::Result<Output> {
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    // Some hours more keep the commit clear of the edges of its day.
    let age = DAY * days_ago + if days_ago > 0 { DAY / 2 } else { DAY / 24 };
    let date = SystemTime::now() - age;
    let date = date.duration_since(UNIX_EPOCH).unwrap().as_secs();
    let date = format!("@{date} +0000");
    let mut git = std::process::Command::new("git");
    for variable in REPOSITORY_VARIABLES {
        git.env_remove(variable);
    }
    git.current_dir(dir)
        .args(["-c", "user.name=brx", "-c", "user.email=brx@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .stdin(Stdio::null())
        .output()
}

/// Fail the test, showing what git said, unless `output` is a success.
fn assert_git_succeeded(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git failed: {stderr}");
}

/// Commit every change under `dir`, dated `days_ago`.
fn commit_all(dir: &Path, days_ago: u32) {
    assert_git_succeeded(&git(dir, &["add", "--all"], days_ago).unwrap());
    assert_git_succeeded(&git(dir, &["commit", "--message", "change"], days_ago).unwrap());
}

/// Like `fixture`, in a new git repository with nothing committed, or `None`
/// where git is not installed, so that tests that need it can skip. A git
/// that is installed and fails is a failure of the test.
fn repository(files: &[(&str, &str)]) -> Option<TempDir> {
    let dir = fixture(files);
    match git(dir.path(), &["init"], 0) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            eprintln!("skipped: git is not installed");
            None
        }
        result => {
            assert_git_succeeded(&result.unwrap());
            Some(dir)
        }
    }
}

/// The commits of each period on one `scale` of a detailed report's
/// activity, oldest first.
fn commits(report: &Value, scale: &str) -> Vec<u64> {
    report["activity"][scale]
        .as_array()
        .unwrap()
        .iter()
        .map(|commits| commits.as_u64().unwrap())
        .collect()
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
fn long_adds_recent_activity_in_a_git_repository() {
    let Some(dir) = repository(&[("main.rs", "fn main() {}\n")]) else {
        return;
    };
    commit_all(dir.path(), 30 * 7);
    fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
    commit_all(dir.path(), 2 * 7);
    fs::write(dir.path().join("b.rs"), "fn b() {}\n").unwrap();
    commit_all(dir.path(), 0);
    fs::write(dir.path().join("c.rs"), "fn c() {}\n").unwrap();
    commit_all(dir.path(), 0);

    // The commit of 30 weeks ago is too old to show.
    let mut expected = vec![0; 24];
    expected[21] = 1;
    expected[23] = 2;
    let report = json(dir.path(), &["-l"]);
    assert_eq!(commits(&report, "weekly_commits"), expected);
    // No commit is in the older half of the weeks, so text draws the days.
    expected[21] = 0;
    expected[9] = 1;
    assert_eq!(commits(&report, "daily_commits"), expected);

    let output = brx_cmd(dir.path()).arg("-l").output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout}");
    assert_eq!(lines[1], "", "{stdout}");
    let bars = lines[0].find('█').unwrap();
    let spark = format!("{}▄{}█", "·".repeat(9), "·".repeat(13));
    assert_eq!(
        lines[2],
        format!(
            "{:<bars$}{spark}  3 commits in the last 24 days",
            "Activity"
        ),
        "{stdout}"
    );
}

#[test]
fn activity_moves_up_to_weeks_once_they_fill_half_the_line() {
    let Some(dir) = repository(&[("main.rs", "fn main() {}\n")]) else {
        return;
    };
    commit_all(dir.path(), 13 * 7);
    fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
    commit_all(dir.path(), 0);

    let output = brx_cmd(dir.path()).arg("-l").output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let spark = format!("{}█{}█", "·".repeat(10), "·".repeat(12));
    let activity = stdout.lines().last().unwrap();
    assert!(
        activity.ends_with(&format!("{spark}  2 commits in the last 24 weeks")),
        "{stdout}"
    );
}

#[test]
fn activity_is_a_detail() {
    let Some(dir) = repository(&[("main.rs", "fn main() {}\n")]) else {
        return;
    };
    commit_all(dir.path(), 0);
    let report = json(dir.path(), &[]);
    assert!(report.get("activity").is_none(), "{report}");
    let output = brx_cmd(dir.path()).output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
}

#[test]
fn activity_covers_only_the_scanned_directory() {
    let Some(dir) = repository(&[("sub/main.rs", "fn main() {}\n")]) else {
        return;
    };
    commit_all(dir.path(), 0);
    fs::write(dir.path().join("top.rs"), "fn top() {}\n").unwrap();
    commit_all(dir.path(), 0);

    let commits = |args: &[&str]| commits(&json(dir.path(), args), "weekly_commits")[23];
    assert_eq!(commits(&["-l"]), 2);
    assert_eq!(commits(&["-l", "sub"]), 1);
}

#[test]
fn activity_is_of_the_scanned_directory_whatever_the_environment_names() {
    let files = [("main.rs", "fn main() {}\n")];
    let (Some(scanned), Some(other)) = (repository(&files), repository(&files)) else {
        return;
    };
    commit_all(scanned.path(), 0);
    commit_all(other.path(), 0);
    fs::write(other.path().join("a.rs"), "fn a() {}\n").unwrap();
    commit_all(other.path(), 0);

    // What git sets for a hook that runs in `other`.
    let output = brx_cmd(scanned.path())
        .args(["-l", "-f", "json"])
        .env("GIT_DIR", other.path().join(".git"))
        .env("GIT_WORK_TREE", other.path())
        .env("GIT_INDEX_FILE", other.path().join(".git/index"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(commits(&report, "weekly_commits")[23], 1, "{report}");
}

#[test]
fn leaves_activity_out_without_a_repository() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    let report = json(dir.path(), &["-l"]);
    assert!(report.get("activity").is_none(), "{report}");
    let output = brx_cmd(dir.path()).arg("-l").output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
}

#[test]
fn leaves_activity_out_before_the_first_commit() {
    let Some(dir) = repository(&[("main.rs", "fn main() {}\n")]) else {
        return;
    };
    let report = json(dir.path(), &["-l"]);
    assert!(report.get("activity").is_none(), "{report}");
}

#[test]
fn leaves_activity_out_when_git_is_not_installed() {
    let Some(dir) = repository(&[("main.rs", "fn main() {}\n")]) else {
        return;
    };
    commit_all(dir.path(), 0);
    // A search path that holds no programs at all.
    let output = brx_cmd(dir.path())
        .args(["-l", "-f", "json"])
        .env("PATH", dir.path().join("no-programs"))
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report.get("activity").is_none(), "{report}");
    assert_eq!(names(&report), ["Rust"]);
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
