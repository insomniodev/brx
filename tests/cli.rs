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
    init(dir.path()).then_some(dir)
}

/// Make `dir` a new git repository with nothing committed, returning false
/// where git is not installed. A git that is installed and fails is a
/// failure of the test.
fn init(dir: &Path) -> bool {
    match git(dir, &["init"], 0) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            eprintln!("skipped: git is not installed");
            false
        }
        result => {
            assert_git_succeeded(&result.unwrap());
            true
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

/// Run `brx` with `args` in `dir` and parse its output, which must be
/// versioned JSON.
fn versioned(dir: &Path, args: &[&str]) -> Value {
    let output = brx_cmd(dir)
        .args(["--format", "json-v1"])
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}: {stderr}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 1, "{report}");
    report
}

/// Run `brx` with `args` in `dir`, which must succeed, and return its text.
fn text(dir: &Path, args: &[&str]) -> String {
    let output = brx_cmd(dir).args(args).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}: {stderr}");
    String::from_utf8(output.stdout).unwrap()
}

/// The `path` of each row in the report's `rows` array, in order.
fn paths<'r>(report: &'r Value, rows: &str) -> Vec<&'r str> {
    report[rows]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["path"].as_str().unwrap())
        .collect()
}

/// The values `--by` takes, as versioned JSON names the unit.
const UNITS: [&str; 3] = ["lines", "bytes", "files"];

/// The skipped files of a detailed versioned report, as written.
fn skipped(binary: u64, generated: u64, vendored: u64, documentation: u64) -> Value {
    serde_json::json!({
        "binary": binary,
        "generated": generated,
        "vendored": vendored,
        "documentation": documentation
    })
}

#[test]
fn by_ranks_lines_bytes_or_files() {
    let wide = format!("{}\n", "x".repeat(100));
    let dir = fixture(&[
        ("a.py", "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n"),
        ("big.rs", &wide),
        ("c1.c", ""),
        ("c2.c", ""),
        ("c3.c", ""),
    ]);
    let ranked = |unit| {
        let report = versioned(dir.path(), &["--by", unit, "-l"]);
        assert_eq!(report["unit"], unit, "{report}");
        assert_eq!(report["report"], "languages", "{report}");
        let names: Vec<String> = names(&report).into_iter().map(String::from).collect();
        (names, report)
    };
    assert_eq!(ranked("lines").0, ["Python", "Rust", "C"]);
    assert_eq!(ranked("bytes").0, ["Rust", "Python", "C"]);
    // Empty files count as files; the tie between the others goes by name.
    let (names, report) = ranked("files");
    assert_eq!(names, ["C", "Python", "Rust"]);
    assert_eq!(report["languages"][0]["percent"], 60.0);
    assert_eq!(report["languages"][0]["files"], 3);
    assert_eq!(report["languages"][0]["lines"], 0);
    assert_eq!(
        report["total"],
        serde_json::json!({ "files": 5, "lines": 11, "bytes": 121 })
    );
}

#[test]
fn zero_totals_give_zero_percentages() {
    let dir = fixture(&[("e.py", ""), ("f.rs", "")]);
    for unit in UNITS {
        let report = versioned(dir.path(), &["--by", unit, "-l"]);
        let expected = if unit == "files" { 50.0 } else { 0.0 };
        for row in report["languages"].as_array().unwrap() {
            assert_eq!(row["percent"].as_f64(), Some(expected), "{unit}: {report}");
        }
        assert_eq!(report["total"]["files"], 2, "{report}");
    }
    let legacy = json(dir.path(), &[]);
    for row in legacy["languages"].as_array().unwrap() {
        assert_eq!(row["percent"].as_f64(), Some(0.0), "{legacy}");
    }
    assert_eq!(
        text(dir.path(), &["--by", "bytes"]),
        "Every recognized source file is empty.\n"
    );
}

#[test]
fn by_lines_is_the_default() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("a.py", "a = 1\nb = 2\n"),
        ("sub/b.c", "int b;\n"),
    ]);
    for args in [&[][..], &["-l"]] {
        let bare = text(dir.path(), args);
        let by_lines = text(dir.path(), &[args, &["--by", "lines"]].concat());
        assert_eq!(bare, by_lines, "{args:?}");
    }
}

#[test]
fn json_keeps_the_0_1_shape_for_languages_by_lines() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("page.html", "<p>\n"),
        ("logo.png", ""),
    ]);
    for args in [&[][..], &["-l"]] {
        let bare = json(dir.path(), args);
        let by_lines = json(dir.path(), &[args, &["--by", "lines"]].concat());
        assert_eq!(bare, by_lines, "{args:?}");
        assert!(bare.get("schema_version").is_none(), "{bare}");
        assert!(bare.get("skipped_files").is_none(), "{bare}");
        assert!(bare.get("warnings").is_none(), "{bare}");
    }
}

#[test]
fn json_v1_has_the_versioned_shape() {
    use serde_json::json;

    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("page.html", "<p>\n"),
        ("notes.md", "# hi\n"),
        ("logo.png", ""),
    ]);
    assert_eq!(
        versioned(dir.path(), &[]),
        json!({
            "schema_version": 1,
            "report": "languages",
            "unit": "lines",
            "languages": [
                { "name": "HTML", "percent": 50.0 },
                { "name": "Rust", "percent": 50.0 }
            ]
        })
    );
    let detailed = json!({
        "schema_version": 1,
        "report": "languages",
        "unit": "bytes",
        "languages": [
            {
                "name": "Rust",
                "percent": 1300.0 / 17.0,
                "kind": "programming",
                "files": 1,
                "lines": 1,
                "bytes": 13
            },
            {
                "name": "HTML",
                "percent": 400.0 / 17.0,
                "kind": "markup",
                "files": 1,
                "lines": 1,
                "bytes": 4
            }
        ],
        "total": { "files": 2, "lines": 2, "bytes": 17 },
        "unrecognized_files": 1,
        "skipped_files": skipped(0, 0, 0, 0),
        "warnings": []
    });
    assert_eq!(versioned(dir.path(), &["-l", "--by", "bytes"]), detailed);
    // A report brx 0.1 could not make is versioned under `-f json` too.
    assert_eq!(json(dir.path(), &["-l", "--by", "bytes"]), detailed);
}

#[test]
fn json_is_versioned_for_every_other_report() {
    let dir = fixture(&[
        ("repo/.git/HEAD", "ref: refs/heads/main\n"),
        ("repo/main.rs", "fn main() {}\n"),
    ]);
    for (args, report) in [
        (&["--by", "bytes"][..], "languages"),
        (&["--by", "files"], "languages"),
        (&["--group-by", "directory"], "directories"),
        (&["--repos", "."], "repositories"),
    ] {
        for format in ["json", "json-v1"] {
            let output = brx_cmd(dir.path())
                .args(["-f", format])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}");
            let document: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(document["schema_version"], 1, "{args:?}: {document}");
            assert_eq!(document["report"], report, "{args:?}: {document}");
            assert!(document["unit"].is_string(), "{args:?}: {document}");
        }
    }
}

#[test]
fn group_by_directory_has_the_versioned_shape() {
    use serde_json::json;

    let dir = fixture(&[("main.rs", "fn main() {}\n"), ("src/lib.rs", "fn a() {}\n")]);
    let rust = |bytes| {
        json!([{ "name": "Rust", "percent": 100.0, "kind": "programming",
                 "files": 1, "lines": 1, "bytes": bytes }])
    };
    assert_eq!(
        versioned(dir.path(), &["--group-by", "directory", "-l"]),
        json!({
            "schema_version": 1,
            "report": "directories",
            "unit": "lines",
            "depth": 1,
            "directories": [
                { "path": ".", "percent": 50.0, "files": 1, "lines": 1, "bytes": 13,
                  "languages": rust(13) },
                { "path": "src", "percent": 50.0, "files": 1, "lines": 1, "bytes": 10,
                  "languages": rust(10) }
            ],
            "total": { "files": 2, "lines": 2, "bytes": 23 },
            "unrecognized_files": 0,
            "skipped_files": skipped(0, 0, 0, 0),
            "warnings": []
        })
    );
}

#[test]
fn group_by_directory_folds_files_into_their_ancestor_at_depth() {
    use serde_json::json;

    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("a/x.rs", "fn x() {}\nfn y() {}\n"),
        ("a/b/c/deep.py", "a = 1\nb = 2\nc = 3\n"),
        ("z/y.py", "pass\n"),
    ]);
    let groups = |args: &[&str]| {
        let args = [&["--group-by", "directory"][..], args].concat();
        let report = versioned(dir.path(), &args);
        let rows: Vec<(String, f64)> = report["directories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let path = row["path"].as_str().unwrap().to_owned();
                (path, row["percent"].as_f64().unwrap())
            })
            .collect();
        (report["depth"].clone(), rows)
    };
    let row = |path: &str, lines: f64| (path.to_owned(), lines * 100.0 / 7.0);
    // Root files group as "."; the tie between it and "z" goes by path.
    let depth_one = (json!(1), vec![row("a", 5.0), row(".", 1.0), row("z", 1.0)]);
    assert_eq!(groups(&[]), depth_one);
    assert_eq!(groups(&["--depth", "1"]), depth_one);
    assert_eq!(
        groups(&["--depth", "2"]),
        (
            json!(2),
            vec![row("a/b", 3.0), row("a", 2.0), row(".", 1.0), row("z", 1.0)]
        )
    );
    assert_eq!(
        groups(&["--depth=9"]).1,
        [
            row("a/b/c", 3.0),
            row("a", 2.0),
            row(".", 1.0),
            row("z", 1.0)
        ]
    );
}

#[test]
fn directory_ties_are_broken_by_path() {
    let dir = fixture(&[
        ("b/x.rs", "fn x() {}\n"),
        ("c/z.rs", "fn z() {}\n"),
        ("a/y.py", "pass\n"),
    ]);
    for unit in ["lines", "files"] {
        let report = versioned(dir.path(), &["--group-by", "directory", "--by", unit]);
        assert_eq!(paths(&report, "directories"), ["a", "b", "c"], "{unit}");
    }
    let stdout = text(dir.path(), &["--group-by", "directory"]);
    let labels: Vec<_> = stdout.lines().map(|line| &line[..1]).collect();
    assert_eq!(labels, ["a", "b", "c"], "{stdout}");
}

#[test]
fn directory_totals_equal_language_totals() {
    let dir = fixture(&[
        (".gitignore", "ignored/\n"),
        ("main.rs", "fn main() {}\n"),
        ("lib/a.py", "a = 1\nb = 2\n"),
        ("lib/deep/b.rs", "fn b() {}\nfn c() {}\nfn d() {}\n"),
        ("lib/deep/conf.json", "{}\n"),
        (".hidden/h.rs", "fn h() {}\n"),
        ("ignored/i.py", "pass\n"),
        ("docs/readme.md", "# a\n\nb\n"),
        ("vendor/v.rs", "fn v() {}\n"),
        (".git/x.rs", "fn x() {}\n"),
    ]);
    let filters: [&[&str]; 9] = [
        &[],
        &["--hidden"],
        &["--no-ignore"],
        &["--hidden", "--no-ignore"],
        &["--include", "*.rs", "--include", "*.md"],
        &["--exclude", "deep"],
        &["--language", "python", "--language", "JSON"],
        &["--all-languages"],
        &["--all-languages", "--exclude", "*.py"],
    ];
    for unit in UNITS {
        for filter in filters {
            let args = [&["-l", "--by", unit][..], filter].concat();
            let languages = versioned(dir.path(), &args);
            for depth in ["1", "2"] {
                let grouped = [&args[..], &["--group-by", "directory", "--depth", depth]].concat();
                let directories = versioned(dir.path(), &grouped);
                assert_eq!(languages["total"], directories["total"], "{grouped:?}");
                let mut sum = [0, 0, 0];
                for row in directories["directories"].as_array().unwrap() {
                    for (i, stat) in ["files", "lines", "bytes"].iter().enumerate() {
                        sum[i] += row[stat].as_u64().unwrap();
                    }
                }
                let total = &languages["total"];
                assert_eq!(sum[0], total["files"], "{grouped:?}");
                assert_eq!(sum[1], total["lines"], "{grouped:?}");
                assert_eq!(sum[2], total["bytes"], "{grouped:?}");
            }
        }
    }
}

#[test]
fn rejects_an_invalid_depth() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    for depth in ["--depth=0", "--depth=-1", "--depth=x"] {
        brx_cmd(dir.path())
            .args(["--group-by", "directory", depth])
            .assert()
            .code(2)
            .stdout("")
            .stderr(contains("invalid value"))
            .stderr(contains("--depth"));
    }
    brx_cmd(dir.path())
        .args(["--group-by", "directory", "--depth", "-1"])
        .assert()
        .code(2)
        .stdout("");
}

#[test]
fn depth_requires_group_by() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    brx_cmd(dir.path())
        .args(["--depth", "2"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(contains("--group-by"));
}

#[test]
fn piped_text_is_not_trimmed_to_a_width() {
    let long = "a_directory_with_a_name_far_longer_than_any_terminal_is_wide_".repeat(3);
    let path = format!("{long}/main.rs");
    let dir = fixture(&[(&path, "fn main() {}\n"), ("b.py", "pass\n")]);
    let stdout = text(dir.path(), &["--group-by", "directory", "-l"]);
    let row = stdout.lines().find(|line| line.starts_with(&long)).unwrap();
    assert!(row.ends_with("1 file   1 line"), "{stdout}");
}

/// What `brx` with `args` prints to a terminal `columns` wide, emulated by
/// `script`, or `None` where `script` is not installed.
#[cfg(target_os = "linux")]
fn text_in_terminal(dir: &Path, columns: usize, args: &str) -> Option<String> {
    let brx = env!("CARGO_BIN_EXE_brx");
    let command = format!("stty cols {columns} rows 24; '{brx}' {args} 2>/dev/null");
    let output = std::process::Command::new("script")
        .args(["-qec", &command, "/dev/null"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .output();
    match output {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        output => {
            let output = output.unwrap();
            assert!(output.status.success(), "{output:?}");
            Some(String::from_utf8(output.stdout).unwrap().replace('\r', ""))
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn narrow_terminals_never_overflow_while_the_bars_can_shrink() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("long_directory/a.py", "a = 1\nb = 2\nc = 3\n"),
        ("src/lib.rs", "fn a() {}\nfn b() {}\n"),
    ]);
    // The longest label, the share and the narrowest bar.
    let narrowest = "long_directory".len() + "  100.0%  ".len() + 8;
    let Some(wide) = text_in_terminal(dir.path(), 200, "--group-by directory -l") else {
        eprintln!("skipped: script is not installed");
        return;
    };
    // Wide enough, every row has its counts.
    assert!(wide.lines().all(|line| line.contains(" file ")), "{wide}");
    for columns in narrowest..=80 {
        for (args, rows) in [
            ("--group-by directory -l", 3),
            ("--group-by directory", 3),
            ("-l", 2),
        ] {
            let stdout = text_in_terminal(dir.path(), columns, args).unwrap();
            assert_eq!(stdout.lines().count(), rows, "{columns}: {stdout}");
            for line in stdout.lines() {
                assert!(line.chars().count() <= columns, "{columns}: {stdout}");
            }
        }
    }
    let narrow = text_in_terminal(dir.path(), narrowest, "--group-by directory -l").unwrap();
    assert_ne!(narrow, wide);
}

#[test]
fn repos_lists_each_child_working_tree_in_path_order() {
    let dir = fixture(&[
        ("ws/b/.git/HEAD", "ref: refs/heads/main\n"),
        ("ws/b/main.rs", "fn main() {}\n"),
        ("ws/a/.git/HEAD", "ref: refs/heads/main\n"),
        ("ws/a/lib.py", "a = 1\nb = 2\n"),
        ("ws/linked/.git", "gitdir: ../b/.git\n"),
        ("ws/linked/app.js", "x;\n"),
        ("ws/plain/notes.rs", "fn n() {}\n"),
        ("ws/a/nested/.git/HEAD", "ref: refs/heads/main\n"),
        ("ws/file.rs", "fn f() {}\n"),
    ]);
    let report = versioned(dir.path(), &["--repos", "ws"]);
    assert_eq!(report["report"], "repositories");
    assert_eq!(paths(&report, "repositories"), ["a", "b", "linked"]);
    let stdout = text(dir.path(), &["--repos", "ws"]);
    let names: Vec<_> = stdout
        .lines()
        .map(|line| &line[..line.find(' ').unwrap()])
        .collect();
    assert_eq!(names, ["a", "b", "linked"], "{stdout}");
}

#[test]
fn repos_rows_agree_with_a_scan_of_each_repository() {
    let dir = fixture(&[
        ("ws/one/.git/HEAD", "ref: refs/heads/main\n"),
        ("ws/one/main.rs", "fn main() {}\n"),
        ("ws/one/lib.py", "a = 1\nb = 2\n"),
        ("ws/one/README.md", "# one\n\nmore\nand more\n"),
        ("ws/one/.hidden/x.rs", "fn x() {}\nfn y() {}\nfn z() {}\n"),
        ("ws/two/.git", "gitdir: ../one/.git\n"),
        ("ws/two/app.js", "let a;\nlet b;\n"),
        ("ws/two/data.json", "{\n}\n"),
        ("ws/two/vendor/v.js", "x;\nx;\nx;\nx;\n"),
    ]);
    let options: [&[&str]; 5] = [
        &[],
        &["--all-languages"],
        &["--hidden"],
        &["--exclude", "*.py"],
        &["--language", "markdown"],
    ];
    for unit in UNITS {
        for option in options {
            let args = [&["-l", "--by", unit][..], option].concat();
            let overview = versioned(dir.path(), &[&args[..], &["--repos", "ws"]].concat());
            assert_eq!(overview["unit"], unit);
            let rows = overview["repositories"].as_array().unwrap();
            assert_eq!(rows.len(), 2, "{overview}");
            for row in rows {
                let path = format!("ws/{}", row["path"].as_str().unwrap());
                let alone = versioned(dir.path(), &[&args[..], &[&path]].concat());
                let leading = alone["languages"].get(0).map(|l| l["name"].clone());
                assert_eq!(row["total"], alone["total"][unit], "{args:?} {path}");
                assert_eq!(row["language"], leading.unwrap_or(Value::Null), "{args:?}");
                for stat in ["files", "lines", "bytes"] {
                    assert_eq!(row[stat], alone["total"][stat], "{args:?} {path}");
                }
            }
        }
    }
}

#[test]
fn repos_shows_an_empty_repository_without_a_last_commit() {
    let dir = fixture(&[
        ("full/main.rs", "fn main() {}\n"),
        ("empty/lib.rs", "fn a() {}\nfn b() {}\n"),
    ]);
    if !init(&dir.path().join("full")) || !init(&dir.path().join("empty")) {
        return;
    }
    commit_all(&dir.path().join("full"), 0);
    let worktree = git(
        &dir.path().join("full"),
        &["worktree", "add", "../linked"],
        0,
    );
    assert_git_succeeded(&worktree.unwrap());
    let log = git(&dir.path().join("full"), &["log", "-1", "--format=%cs"], 0).unwrap();
    assert_git_succeeded(&log);
    let day = String::from_utf8(log.stdout).unwrap().trim().to_owned();

    assert_eq!(
        versioned(dir.path(), &["--repos", "."]),
        serde_json::json!({
            "schema_version": 1,
            "report": "repositories",
            "unit": "lines",
            "repositories": [
                { "path": "empty", "language": "Rust", "total": 2, "last_commit": null },
                { "path": "full", "language": "Rust", "total": 1, "last_commit": day },
                { "path": "linked", "language": "Rust", "total": 1, "last_commit": day }
            ]
        })
    );
    assert_eq!(
        text(dir.path(), &["--repos", "."]),
        format!(
            "empty   Rust  2 lines\n\
             full    Rust  1 line   {day}\n\
             linked  Rust  1 line   {day}\n"
        )
    );
}

#[test]
fn repos_never_dates_a_repository_by_the_one_around_it() {
    let Some(dir) = repository(&[("ws/fake/.git/HEAD", "not a repository\n")]) else {
        return;
    };
    fs::write(dir.path().join("ws/fake/main.rs"), "fn main() {}\n").unwrap();
    commit_all(dir.path(), 0);
    let report = versioned(dir.path(), &["--repos", "ws"]);
    assert_eq!(report["repositories"][0]["path"], "fake", "{report}");
    assert_eq!(
        report["repositories"][0]["last_commit"],
        Value::Null,
        "{report}"
    );
}

#[test]
fn repos_fails_on_a_bad_glob_even_without_repositories() {
    let dir = fixture(&[("ws/plain/main.rs", "fn main() {}\n")]);
    brx_cmd(dir.path())
        .args(["--repos", "ws", "--include", "a["])
        .assert()
        .failure()
        .stdout("")
        .stderr(contains("brx: invalid glob a["));
}

#[cfg(unix)]
#[test]
fn repos_warns_about_an_unreadable_repository_and_lists_the_rest() {
    let dir = fixture(&[
        ("ok/.git/HEAD", "ref: refs/heads/main\n"),
        ("ok/main.rs", "fn main() {}\n"),
        ("locked/.git/HEAD", "ref: refs/heads/main\n"),
        ("locked/a.py", "pass\n"),
        ("zz/.git/HEAD", "ref: refs/heads/main\n"),
        ("zz/b.c", "int b;\n"),
    ]);
    let can_list = |path: &Path| fs::read_dir(path).is_ok();
    while_unreadable(&dir.path().join("locked"), can_list, || {
        let output = brx_cmd(dir.path())
            .args(["--repos", ".", "-l", "-f", "json-v1"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.starts_with("brx: warning: ./locked: "), "{stderr}");
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(paths(&report, "repositories"), ["ok", "zz"]);
        assert_eq!(report["warnings"][0]["path"], "./locked", "{report}");
        assert_eq!(report["warnings"][0]["kind"], "unreadable", "{report}");

        brx_cmd(dir.path())
            .args(["--repos", ".", "--strict"])
            .assert()
            .code(1)
            .stdout(contains("ok"))
            .stdout(contains("zz"))
            .stderr(contains("brx: incomplete scan: 1 warning\n"));
    });
}

#[test]
fn repos_conflicts_with_a_path_and_group_by() {
    let dir = fixture(&[("repo/.git/HEAD", ""), ("repo/main.rs", "fn main() {}\n")]);
    for args in [
        &["--repos", ".", "repo"][..],
        &["--repos", ".", "--group-by", "directory"],
    ] {
        brx_cmd(dir.path())
            .args(args)
            .assert()
            .code(2)
            .stdout("")
            .stderr(contains("cannot be used with"));
    }
}

#[test]
fn hidden_counts_hidden_files_but_never_git() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        (".hidden/tool.py", "pass\n"),
        (".git/hooks/pre-commit.sh", "exit 0\n"),
        ("sub/.git/config.rb", "puts 1\n"),
    ]);
    assert_eq!(names(&json(dir.path(), &[])), ["Rust"]);
    let report = json(dir.path(), &["--hidden", "-l"]);
    assert_eq!(names(&report), ["Python", "Rust"]);
    assert_eq!(report["total"]["files"], 2);
}

#[test]
fn no_ignore_counts_ignored_files() {
    let dir = fixture(&[
        (".gitignore", "build/\n"),
        (".ignore", "*.c\n"),
        ("main.py", "pass\n"),
        ("build/gen.rs", "fn gen() {}\n"),
        ("x.c", "int x;\n"),
    ]);
    assert_eq!(names(&json(dir.path(), &[])), ["Python"]);
    assert_eq!(
        names(&json(dir.path(), &["--no-ignore"])),
        ["C", "Python", "Rust"]
    );
}

#[test]
fn include_and_exclude_globs_pick_the_files() {
    let dir = fixture(&[
        ("src/main.rs", "fn main() {}\n"),
        ("src/gen_a.rs", "fn a() {}\n"),
        ("src/b.py", "pass\n"),
        ("tests/t.rs", "fn t() {}\n"),
        ("lib/x.c", "int x;\n"),
        ("top.go", "package top\n"),
    ]);
    let counted = |args: &[&str]| {
        let report = json(dir.path(), &[args, &["-l"]].concat());
        let names: Vec<String> = names(&report).into_iter().map(String::from).collect();
        (names, report["total"]["files"].as_u64().unwrap())
    };
    let both = counted(&["--include", "*.rs", "--include", "*.py"]);
    assert_eq!(both, (vec!["Rust".into(), "Python".into()], 4));
    // Exclude wins where both match.
    let overlap = counted(&["--include", "*.rs", "--exclude", "gen_*"]);
    assert_eq!(overlap, (vec!["Rust".into()], 2));
    let directory = counted(&["--exclude", "src", "--exclude", "tests"]);
    assert_eq!(directory, (vec!["C".into(), "Go".into()], 2));
}

#[cfg(unix)]
#[test]
fn an_excluded_directory_is_not_entered() {
    let dir = fixture(&[("main.rs", "fn main() {}\n"), ("locked/a.py", "pass\n")]);
    let can_list = |path: &Path| fs::read_dir(path).is_ok();
    while_unreadable(&dir.path().join("locked"), can_list, || {
        brx_cmd(dir.path())
            .args(["--exclude", "locked", "--strict"])
            .assert()
            .success()
            .stderr("");
    });
}

#[test]
fn fails_on_a_bad_glob() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    for flag in ["--include", "--exclude"] {
        brx_cmd(dir.path())
            .args([flag, "a["])
            .assert()
            .code(1)
            .stdout("")
            .stderr(contains("brx: invalid glob a["));
    }
}

#[test]
fn language_counts_only_the_named_languages_whatever_their_kind() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("README.md", "# a\n\nb\n"),
        ("conf.json", "{}\n"),
        ("a.py", "pass\n"),
    ]);
    let report = json(
        dir.path(),
        &["--language", "markdown", "--language", "RUST"],
    );
    assert_eq!(names(&report), ["Markdown", "Rust"]);
    brx_cmd(dir.path())
        .args(["--language", "Klingon"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(contains("invalid value 'Klingon'"));
}

#[test]
fn all_languages_adds_data_and_prose() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("README.md", "# a\n\nb\n"),
        ("conf.json", "{}\n"),
        ("a.py", "pass\n"),
    ]);
    assert_eq!(names(&json(dir.path(), &[])), ["Python", "Rust"]);
    assert_eq!(
        names(&json(dir.path(), &["--all-languages"])),
        ["Markdown", "JSON", "Python", "Rust"]
    );
}

#[test]
fn skips_binary_generated_and_vendored_files() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("blob.rs", "fn\0main\n"),
        ("app.min.js", "x;\n"),
        (
            "gen.go",
            "// Code generated by x. DO NOT EDIT.\npackage x\n",
        ),
        ("Cargo.lock", "version = 3\n"),
        ("vendor/v.rs", "fn v() {}\n"),
        ("node_modules/pkg/index.js", "x;\n"),
        ("node_modules/pkg/LICENSE", "MIT\n"),
        ("LICENSE", "MIT\n"),
    ]);
    let report = versioned(dir.path(), &["-l"]);
    assert_eq!(names(&report), ["Rust"]);
    assert_eq!(report["total"]["files"], 1);
    assert_eq!(report["skipped_files"], skipped(1, 3, 3, 0));
    assert_eq!(report["unrecognized_files"], 1);
}

#[test]
fn gitattributes_overrides_classification() {
    let dir = fixture(&[
        (
            ".gitattributes",
            "src/copied.rs linguist-vendored\n\
             vendor/** -linguist-vendored\n\
             app.min.js linguist-generated=false\n\
             docs/** linguist-documentation\n\
             *.inc linguist-language=Rust\n\
             *.md linguist-detectable\n",
        ),
        ("main.rs", "fn main() {}\n"),
        ("src/copied.rs", "fn c() {}\n"),
        ("vendor/ours.c", "int a;\nint b;\n"),
        ("app.min.js", "x;\n"),
        ("docs/guide.py", "pass\n"),
        ("macros.inc", "m!{}\nm!{}\nm!{}\n"),
        ("README.md", "# a\n"),
    ]);
    let report = versioned(dir.path(), &["-l"]);
    assert_eq!(names(&report), ["Rust", "C", "JavaScript", "Markdown"]);
    assert_eq!(report["languages"][0]["files"], 2);
    assert_eq!(report["total"]["lines"], 8);
    assert_eq!(report["skipped_files"], skipped(0, 0, 1, 1));
    assert_eq!(report["unrecognized_files"], 0);
    assert_eq!(report["warnings"], serde_json::json!([]));
}

#[test]
fn detects_file_name_families_ambiguous_headers_and_wrapped_shebangs() {
    let dir = fixture(&[
        ("Dockerfile.dev", "FROM x\nRUN y\n"),
        ("include/foo.h", "class Foo {};\n"),
        ("include/bar.h", "int bar;\n"),
        ("run", "\u{feff}#!/usr/bin/env FOO=1 python3\nprint()\n"),
    ]);
    let report = json(dir.path(), &["-l"]);
    assert_eq!(names(&report), ["Dockerfile", "Python", "C", "C++"]);
    assert_eq!(report["unrecognized_files"], 0);
}

#[test]
fn strict_fails_after_writing_the_whole_report() {
    for (rules, count) in [("[z-a]\n", "1 warning"), ("[z-a]\n[y-b]\n", "2 warnings")] {
        let dir = fixture(&[(".gitignore", rules), ("main.rs", "fn main() {}\n")]);
        for args in [&[][..], &["-l", "-f", "json-v1"]] {
            let lenient = brx_cmd(dir.path()).args(args).output().unwrap();
            assert!(lenient.status.success());
            let strict = brx_cmd(dir.path())
                .args(args)
                .arg("--strict")
                .output()
                .unwrap();
            assert_eq!(strict.status.code(), Some(1), "{args:?}");
            assert_eq!(strict.stdout, lenient.stdout, "{args:?}");
            let stderr = String::from_utf8(strict.stderr).unwrap();
            let expected = format!(
                "{}brx: incomplete scan: {count}\n",
                String::from_utf8(lenient.stderr).unwrap()
            );
            assert_eq!(stderr, expected);
        }
    }
    let clean = fixture(&[("main.rs", "fn main() {}\n")]);
    brx_cmd(clean.path())
        .arg("--strict")
        .assert()
        .success()
        .stderr("");
}

#[cfg(unix)]
#[test]
fn release_gate_views_agree_on_one_fixture() {
    use serde_json::json;

    let dir = fixture(&[
        ("ws/app/.git/HEAD", "ref: refs/heads/main\n"),
        ("ws/app/.gitignore", "build/\n[z-a]\n"),
        (
            "ws/app/.gitattributes",
            "third_party/** -linguist-vendored\n\
             src/schema.rs linguist-generated\n\
             docs/** linguist-documentation\n\
             *.inc linguist-language=Rust\n\
             !x linguist-vendored\n",
        ),
        ("ws/app/src/main.rs", "fn main() {}\nfn a() {}\nfn b() {}\n"),
        ("ws/app/src/lib.py", "a = 1\nb = 2\n"),
        ("ws/app/src/gen.rs", "fn g() {}\n"),
        ("ws/app/src/schema.rs", "fn s() {}\n"),
        ("ws/app/src/macros.inc", "m!{}\nm!{}\n"),
        ("ws/app/src/blob.rs", "fn\0x\n"),
        ("ws/app/src/secret.rs", "fn x() {}\n"),
        ("ws/app/build/out.rs", "fn o() {}\n"),
        ("ws/app/vendor/dep.rs", "fn d() {}\n"),
        ("ws/app/docs/x.py", "pass\n"),
        ("ws/app/third_party/lib.c", "int x;\n"),
        ("ws/app/tools/run.sh", "echo\n"),
        ("ws/app/NOTES", "notes\n"),
        ("ws/notes/n.rs", "fn n() {}\n"),
    ]);
    let filters = [
        "--include",
        "*.rs",
        "--include",
        "*.py",
        "--include",
        "*.c",
        "--include",
        "*.inc",
        "--include",
        "NOTES",
        "--exclude",
        "src/gen*",
    ];
    let views: [&[&str]; 3] = [
        &["ws/app"],
        &["--group-by", "directory", "ws/app"],
        &["--repos", "ws"],
    ];
    let can_open = |path: &Path| fs::File::open(path).is_ok();
    while_unreadable(&dir.path().join("ws/app/src/secret.rs"), can_open, || {
        // The same diagnostics, and under --strict a failure after the
        // whole report, in every view.
        let mut diagnostics = Vec::new();
        for view in views {
            let args = [&filters[..], view].concat();
            let lenient = brx_cmd(dir.path()).args(&args).output().unwrap();
            assert!(lenient.status.success(), "{view:?}");
            let strict = brx_cmd(dir.path())
                .args(&args)
                .arg("--strict")
                .output()
                .unwrap();
            assert_eq!(strict.status.code(), Some(1), "{view:?}");
            assert_eq!(strict.stdout, lenient.stdout, "{view:?}");
            let warnings = String::from_utf8(lenient.stderr).unwrap();
            let expected = format!("{warnings}brx: incomplete scan: 3 warnings\n");
            assert_eq!(String::from_utf8(strict.stderr).unwrap(), expected);
            diagnostics.push(warnings);
        }
        assert_eq!(diagnostics[0], diagnostics[1]);
        assert_eq!(diagnostics[0], diagnostics[2]);

        let detailed = |view: &[&str], unit: &str| {
            let args = [&filters[..], &["-l", "--by", unit], view].concat();
            versioned(dir.path(), &args)
        };
        let languages = detailed(views[0], "lines");
        assert_eq!(names(&languages), ["Rust", "Python", "C"]);
        assert_eq!(
            languages["total"],
            json!({ "files": 4, "lines": 8, "bytes": 62 })
        );
        assert_eq!(languages["unrecognized_files"], 1);
        assert_eq!(languages["skipped_files"], skipped(1, 1, 1, 1));
        let warnings = languages["warnings"].as_array().unwrap();
        let summary: Vec<_> = warnings
            .iter()
            .map(|w| (w["path"].as_str().unwrap(), w["kind"].as_str().unwrap()))
            .collect();
        assert_eq!(
            summary,
            [
                ("ws/app/.gitattributes", "attributes"),
                ("ws/app/.gitignore", "ignore_rule"),
                ("ws/app/src/secret.rs", "unreadable"),
            ]
        );
        let printed: Vec<_> = warnings
            .iter()
            .map(|w| format!("brx: warning: {}", w["message"].as_str().unwrap()))
            .collect();
        assert_eq!(diagnostics[0].lines().collect::<Vec<_>>(), printed);
        for warning in warnings {
            let message = warning["message"].as_str().unwrap();
            let path = warning["path"].as_str().unwrap();
            assert!(message.starts_with(&format!("{path}: ")), "{message}");
        }

        for unit in UNITS {
            let languages = detailed(views[0], unit);
            let directories = detailed(views[1], unit);
            let repositories = detailed(views[2], unit);
            assert_eq!(paths(&directories, "directories"), ["src", "third_party"]);
            assert_eq!(directories["total"], languages["total"], "{unit}");
            assert_eq!(directories["warnings"], languages["warnings"], "{unit}");
            assert_eq!(directories["skipped_files"], languages["skipped_files"]);
            assert_eq!(repositories["warnings"], languages["warnings"], "{unit}");
            assert_eq!(paths(&repositories, "repositories"), ["app"]);
            let app = &repositories["repositories"][0];
            assert_eq!(app["total"], languages["total"][unit], "{unit}");
            assert_eq!(app["language"], languages["languages"][0]["name"]);
            for stat in ["files", "lines", "bytes"] {
                assert_eq!(app[stat], languages["total"][stat], "{unit}");
            }
        }
    });
}
