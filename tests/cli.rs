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

/// Run `brx` with `args` in `dir`, which must succeed, and parse its JSON
/// output, which must name the schema version.
fn json(dir: &Path, args: &[&str]) -> Value {
    let output = brx_cmd(dir)
        .args(["--format", "json"])
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}: {stderr}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 1, "{report}");
    report
}

/// Make `path` unreadable, run `check`, then restore it so the fixture can be
/// deleted. `check` does not run for a user that permissions do not stop,
/// such as root.
#[cfg(unix)]
fn while_unreadable(path: &Path, is_readable: fn(&Path) -> bool, check: impl FnOnce()) {
    with_mode(path, 0o000, is_readable, check);
}

/// Give `path` the permission bits `mode`, run `check`, then restore it so
/// the fixture can be deleted. `check` does not run when `is_readable` says
/// that permissions do not stop this user, as for root.
#[cfg(unix)]
fn with_mode(path: &Path, mode: u32, is_readable: fn(&Path) -> bool, check: impl FnOnce()) {
    use std::os::unix::fs::PermissionsExt;

    let original = fs::metadata(path).unwrap().permissions();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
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
fn activity_adds_recent_commits_in_a_git_repository() {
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
    let report = json(dir.path(), &["--activity"]);
    assert_eq!(commits(&report, "weekly_commits"), expected);
    // No commit is in the older half of the weeks, so text draws the days.
    expected[21] = 0;
    expected[9] = 1;
    assert_eq!(commits(&report, "daily_commits"), expected);

    let stdout = text(dir.path(), &["--activity"]);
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

    let stdout = text(dir.path(), &["--activity"]);
    let spark = format!("{}█{}█", "·".repeat(10), "·".repeat(12));
    let activity = stdout.lines().last().unwrap();
    assert!(
        activity.ends_with(&format!("{spark}  2 commits in the last 24 weeks")),
        "{stdout}"
    );
}

#[test]
fn activity_is_added_only_when_asked_for() {
    let Some(dir) = repository(&[("main.rs", "fn main() {}\n")]) else {
        return;
    };
    commit_all(dir.path(), 0);
    for args in [&[][..], &["-l"]] {
        let report = json(dir.path(), args);
        assert!(report.get("activity").is_none(), "{args:?}: {report}");
        let stdout = text(dir.path(), args);
        assert_eq!(stdout.lines().count(), 1, "{args:?}: {stdout}");
    }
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
    assert_eq!(commits(&["--activity"]), 2);
    assert_eq!(commits(&["--activity", "sub"]), 1);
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
        .args(["--activity", "-f", "json"])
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
        .code(1)
        .stdout("")
        .stderr(contains("brx: missing is not a directory"));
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

/// The values `--unit` takes, as JSON names the unit.
const UNITS: [&str; 3] = ["lines", "bytes", "files"];

/// The skipped files of a detailed report, as written.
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
        let report = json(dir.path(), &["--unit", unit, "-l"]);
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
        let report = json(dir.path(), &["--unit", unit, "-l"]);
        let expected = if unit == "files" { 50.0 } else { 0.0 };
        for row in report["languages"].as_array().unwrap() {
            assert_eq!(row["percent"].as_f64(), Some(expected), "{unit}: {report}");
        }
        assert_eq!(report["total"]["files"], 2, "{report}");
    }
    let plain = json(dir.path(), &[]);
    for row in plain["languages"].as_array().unwrap() {
        assert_eq!(row["percent"].as_f64(), Some(0.0), "{plain}");
    }
    assert_eq!(
        text(dir.path(), &["--unit", "bytes"]),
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
        let by_lines = text(dir.path(), &[args, &["--unit", "lines"]].concat());
        assert_eq!(bare, by_lines, "{args:?}");
    }
}

#[test]
fn json_has_the_documented_shape() {
    use serde_json::json;

    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("page.html", "<p>\n"),
        ("notes.md", "# hi\n"),
        ("logo.png", ""),
    ]);
    assert_eq!(
        json(dir.path(), &[]),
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
    assert_eq!(json(dir.path(), &["-l", "--unit", "bytes"]), detailed);
}

#[test]
fn json_names_its_report_and_unit_whatever_the_options() {
    let dir = fixture(&[
        ("repo/.git/HEAD", "ref: refs/heads/main\n"),
        ("repo/main.rs", "fn main() {}\n"),
    ]);
    for (args, report, unit) in [
        (&[][..], "languages", "lines"),
        (&["-l"], "languages", "lines"),
        (&["--unit", "bytes"], "languages", "bytes"),
        (&["--unit", "files"], "languages", "files"),
        (&["--group-by", "directory"], "directories", "lines"),
        (&["--repos"], "repositories", "lines"),
    ] {
        let document = json(dir.path(), args);
        assert_eq!(document["report"], report, "{args:?}: {document}");
        assert_eq!(document["unit"], unit, "{args:?}: {document}");
    }
}

#[cfg(unix)]
#[test]
fn json_keeps_its_shape_when_git_cannot_answer() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    let bin = fake_git("exit 1");
    let asked = brx_cmd(dir.path())
        .args(["-f", "json", "--git", "--activity"])
        .env("PATH", bin.path())
        .output()
        .unwrap();
    assert!(asked.status.success());
    assert_ne!(String::from_utf8(asked.stderr).unwrap(), "");
    let asked: Value = serde_json::from_slice(&asked.stdout).unwrap();
    assert_eq!(asked, json(dir.path(), &[]));
}

#[test]
fn group_by_directory_has_the_documented_shape() {
    use serde_json::json;

    let dir = fixture(&[("main.rs", "fn main() {}\n"), ("src/lib.rs", "fn a() {}\n")]);
    let rust = |bytes| {
        json!([{ "name": "Rust", "percent": 100.0, "kind": "programming",
                 "files": 1, "lines": 1, "bytes": bytes }])
    };
    assert_eq!(
        json(dir.path(), &["--group-by", "directory", "-l"]),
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
        let report = json(dir.path(), &args);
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
        let report = json(dir.path(), &["--group-by", "directory", "--unit", unit]);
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
            let args = [&["-l", "--unit", unit][..], filter].concat();
            let languages = json(dir.path(), &args);
            for depth in ["1", "2"] {
                let grouped = [&args[..], &["--group-by", "directory", "--depth", depth]].concat();
                let directories = json(dir.path(), &grouped);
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
fn depth_alone_groups_by_directory() {
    let dir = fixture(&[("main.rs", "fn main() {}\n"), ("a/b/x.rs", "fn x() {}\n")]);
    for depth in ["1", "2"] {
        let alone = json(dir.path(), &["--depth", depth, "-l"]);
        assert_eq!(alone["report"], "directories", "{alone}");
        let named = ["--group-by", "directory", "--depth", depth, "-l"];
        assert_eq!(alone, json(dir.path(), &named), "{depth}");
    }
    assert_eq!(
        text(dir.path(), &["--depth", "1"]),
        text(dir.path(), &["--group-by", "directory"])
    );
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
fn repos_lists_each_working_tree_at_any_depth_in_path_order() {
    let dir = fixture(&[
        ("ws/b/.git/HEAD", "ref: refs/heads/main\n"),
        ("ws/b/main.rs", "fn main() {}\n"),
        ("ws/a/.git/HEAD", "ref: refs/heads/main\n"),
        ("ws/a/lib.py", "a = 1\nb = 2\n"),
        ("ws/linked/.git", "gitdir: ../b/.git\n"),
        ("ws/linked/app.js", "x;\n"),
        ("ws/plain/notes.rs", "fn n() {}\n"),
        ("ws/plain/deep/c/.git/HEAD", "ref: refs/heads/main\n"),
        ("ws/a/nested/.git/HEAD", "ref: refs/heads/main\n"),
        ("ws/file.rs", "fn f() {}\n"),
    ]);
    let report = json(dir.path(), &["--repos", "ws"]);
    assert_eq!(report["report"], "repositories");
    let expected = ["a", "a/nested", "b", "linked", "plain/deep/c"];
    assert_eq!(paths(&report, "repositories"), expected);
    // The workspace is PATH, wherever it is named, and `.` without one.
    assert_eq!(json(dir.path(), &["ws", "--repos"]), report);
    assert_eq!(json(&dir.path().join("ws"), &["--repos"]), report);
    let stdout = text(dir.path(), &["--repos", "ws"]);
    let names: Vec<_> = stdout
        .lines()
        .map(|line| line.split(' ').next().unwrap())
        .collect();
    assert_eq!(names, [&expected[..], &["", "Total"]].concat(), "{stdout}");
}

/// A Rust file of `lines` lines.
fn lines_of_rust(lines: usize) -> String {
    "fn f() {}\n".repeat(lines)
}

/// A workspace whose every Rust file has a power of two lines, so that a
/// total tells which files it counts: some in repositories, some in
/// repositories inside others, some in none, and some that only `--hidden`
/// or `--no-ignore` choose.
fn mixed_workspace() -> TempDir {
    let files = [
        ("ws/top.rs", lines_of_rust(1)),
        ("ws/app/.git/HEAD", String::new()),
        ("ws/app/main.rs", lines_of_rust(2)),
        ("ws/app/.gitignore", String::from("ignored/\n")),
        // A submodule, and a clone inside it.
        (
            "ws/app/sub/.git",
            String::from("gitdir: ../.git/modules/sub\n"),
        ),
        ("ws/app/sub/lib.rs", lines_of_rust(4)),
        ("ws/app/sub/inner/.git/HEAD", String::new()),
        ("ws/app/sub/inner/x.rs", lines_of_rust(8)),
        // A dependency, as a submodule and as plain files.
        ("ws/app/third_party/dep/.git", String::from("gitdir: x\n")),
        ("ws/app/third_party/dep/d.rs", lines_of_rust(16)),
        ("ws/app/third_party/loose.rs", lines_of_rust(32)),
        // Linked worktrees, one hidden inside its repository.
        (
            "ws/app/.worktrees/wip/.git",
            String::from("gitdir: ../../.git/worktrees/wip\n"),
        ),
        ("ws/app/.worktrees/wip/w.rs", lines_of_rust(64)),
        (
            "ws/app-feature/.git",
            String::from("gitdir: ../app/.git/worktrees/app-feature\n"),
        ),
        ("ws/app-feature/main.rs", lines_of_rust(128)),
        ("ws/group/deep/lib/.git/HEAD", String::new()),
        ("ws/group/deep/lib/l.rs", lines_of_rust(256)),
        ("ws/group/notes.rs", lines_of_rust(512)),
        ("ws/node_modules/pkg/.git/HEAD", String::new()),
        ("ws/node_modules/pkg/p.rs", lines_of_rust(1024)),
        ("ws/app/ignored/r/.git/HEAD", String::new()),
        ("ws/app/ignored/r/r.rs", lines_of_rust(2048)),
    ];
    let files: Vec<_> = files
        .iter()
        .map(|(path, text)| (*path, text.as_str()))
        .collect();
    fixture(&files)
}

/// Each repository of an overview, as its path and total.
fn totals(report: &Value) -> Vec<(&str, u64)> {
    let rows = report["repositories"].as_array().unwrap().iter();
    rows.map(|row| {
        (
            row["path"].as_str().unwrap(),
            row["total"].as_u64().unwrap(),
        )
    })
    .collect()
}

#[test]
fn repos_counts_each_file_once_in_a_mixed_workspace() {
    let dir = mixed_workspace();
    let chosen = [
        ("app", 2),
        ("app/sub", 4),
        ("app/sub/inner", 8),
        ("app-feature", 128),
        ("group/deep/lib", 256),
    ];
    let hidden = [&chosen[..1], &[("app/.worktrees/wip", 64)], &chosen[1..]].concat();
    let ignored = [&chosen[..1], &[("app/ignored/r", 2048)], &chosen[1..]].concat();
    for (option, expected) in [
        (&[][..], chosen.to_vec()),
        (&["--hidden"], hidden),
        (&["--no-ignore"], ignored),
    ] {
        let args = [&["--repos", "ws", "-l"][..], option].concat();
        let report = json(dir.path(), &args);
        assert_eq!(totals(&report), expected, "{option:?}");
        // Each file has a bit of its own: a total is the set it counts.
        let sum: u64 = expected.iter().map(|(_, lines)| lines).sum();
        assert_eq!(report["total"]["lines"], sum, "{option:?}");
        assert_eq!(report["total"]["files"], expected.len(), "{option:?}");
        assert_eq!(report["languages"][0]["lines"], sum, "{option:?}");
        assert_eq!(report["partial"], false, "{option:?}");
        // The third_party file, and not the dependency's own files.
        assert_eq!(report["skipped_files"]["vendored"], 1, "{option:?}");
    }
    // A plain scan counts the repositories inside one as part of it.
    let app = json(dir.path(), &["-l", "ws/app"]);
    assert_eq!(app["total"]["lines"], 2 + 4 + 8);
    assert_eq!(
        text(dir.path(), &["--repos", "ws"]),
        "app             Rust    2 lines\n\
         app/sub         Rust    4 lines\n\
         app/sub/inner   Rust    8 lines\n\
         app-feature     Rust  128 lines\n\
         group/deep/lib  Rust  256 lines\n\
         \n\
         Total           Rust  398 lines\n"
    );
}

#[test]
fn repos_of_a_repository_lists_it_first_as_dot() {
    let dir = mixed_workspace();
    let report = json(dir.path(), &["--repos", "ws/app"]);
    assert_eq!(totals(&report), [(".", 2), ("sub", 4), ("sub/inner", 8)]);
    let stdout = text(dir.path(), &["--repos", "ws/app"]);
    assert!(
        stdout.starts_with(".          Rust   2 lines\n"),
        "{stdout}"
    );
}

#[test]
fn repos_warns_once_about_a_rule_that_scans_share() {
    let dir = fixture(&[
        ("ws/.gitignore", "[z-a]\n"),
        ("ws/a/.git/HEAD", ""),
        ("ws/a/.gitignore", "[y-b]\n"),
        ("ws/a/a.rs", "fn a() {}\n"),
        ("ws/a/inner/.git/HEAD", ""),
        ("ws/a/inner/i.rs", "fn i() {}\n"),
        ("ws/b/.git/HEAD", ""),
        ("ws/b/b.rs", "fn b() {}\n"),
    ]);
    // However PATH is written, the repositories inside a directory read
    // its ignore files too, by another path.
    for (cwd, path) in [(".", "ws"), (".", "ws/"), ("ws", "."), ("ws/a", "..")] {
        let output = brx_cmd(&dir.path().join(cwd))
            .args(["--repos", path])
            .output()
            .unwrap();
        assert!(output.status.success(), "{path}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr.lines().count(), 2, "{cwd} {path}: {stderr}");
        assert!(
            stderr.contains("[z-a]") && stderr.contains("[y-b]"),
            "{stderr}"
        );
    }
}

#[cfg(unix)]
#[test]
fn repos_keeps_the_rest_when_a_repository_cannot_be_read() {
    let dir = mixed_workspace();
    let whole = json(dir.path(), &["--repos", "ws"]);
    let can_list = |path: &Path| fs::read_dir(path).is_ok();
    // A repository the search, the scan around it or its own scan cannot
    // read: as it cannot be entered, or only not listed.
    for (path, mode) in [
        ("ws/group/deep/lib", 0o000),
        ("ws/app/sub", 0o000),
        ("ws/group/deep/lib", 0o100),
        ("ws/app/sub", 0o100),
    ] {
        let missing = |row: &(&str, u64)| row.0.starts_with(path.trim_start_matches("ws/"));
        with_mode(&dir.path().join(path), mode, can_list, || {
            let output = brx_cmd(dir.path())
                .args(["--repos", "ws", "-f", "json", "-l"])
                .output()
                .unwrap();
            assert!(output.status.success(), "{path} {mode:o}");
            let stderr = String::from_utf8(output.stderr).unwrap();
            let warning = format!("brx: warning: ws/{}: ", path.trim_start_matches("ws/"));
            assert!(stderr.starts_with(&warning), "{path} {mode:o}: {stderr}");
            assert_eq!(stderr.lines().count(), 1, "{stderr}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["partial"], true, "{path} {mode:o}");
            assert_eq!(report["warnings"][0]["kind"], "unreadable");
            // Every other repository is as it was, and they add up.
            let rest: Vec<_> = totals(&whole).into_iter().filter(|r| !missing(r)).collect();
            assert_eq!(totals(&report), rest, "{path} {mode:o}");
            let sum: u64 = rest.iter().map(|(_, lines)| lines).sum();
            assert_eq!(report["total"]["lines"], sum, "{path} {mode:o}");

            let text = brx_cmd(dir.path())
                .args(["--repos", "ws", "--strict"])
                .output()
                .unwrap();
            assert_eq!(text.status.code(), Some(3), "{path} {mode:o}");
            let stdout = String::from_utf8(text.stdout).unwrap();
            let last = stdout.lines().last().unwrap();
            assert!(last.starts_with("Partial  "), "{path} {mode:o}: {stdout}");
            assert!(last.ends_with(&format!("Rust  {sum} lines")), "{stdout}");
        });
    }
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
            let args = [&["-l", "--unit", unit][..], option].concat();
            let overview = json(dir.path(), &[&args[..], &["--repos", "ws"]].concat());
            assert_eq!(overview["unit"], unit);
            let rows = overview["repositories"].as_array().unwrap();
            assert_eq!(rows.len(), 2, "{overview}");
            for row in rows {
                let path = format!("ws/{}", row["path"].as_str().unwrap());
                let alone = json(dir.path(), &[&args[..], &[&path]].concat());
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
        json(dir.path(), &["--repos", "."]),
        serde_json::json!({
            "schema_version": 1,
            "report": "repositories",
            "unit": "lines",
            "repositories": [
                { "path": "empty", "percent": 50.0, "language": "Rust", "total": 2,
                  "last_commit": null },
                { "path": "full", "percent": 25.0, "language": "Rust", "total": 1,
                  "last_commit": day },
                { "path": "linked", "percent": 25.0, "language": "Rust", "total": 1,
                  "last_commit": day }
            ],
            "languages": [{ "name": "Rust", "percent": 100.0 }],
            "partial": false
        })
    );
    assert_eq!(
        text(dir.path(), &["--repos", "."]),
        format!(
            "empty   Rust  2 lines\n\
             full    Rust  1 line   {day}\n\
             linked  Rust  1 line   {day}\n\
             \n\
             Total   Rust  4 lines  {day}\n"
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
    let report = json(dir.path(), &["--repos", "ws"]);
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
            .args(["--repos", ".", "-l", "-f", "json"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.starts_with("brx: warning: ./locked: "), "{stderr}");
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(paths(&report, "repositories"), ["ok", "zz"]);
        assert_eq!(report["partial"], true, "{report}");
        assert_eq!(report["warnings"][0]["path"], "./locked", "{report}");
        assert_eq!(report["warnings"][0]["kind"], "unreadable", "{report}");

        brx_cmd(dir.path())
            .args(["--repos", ".", "--strict"])
            .assert()
            .code(3)
            .stdout(contains("ok"))
            .stdout(contains("zz"))
            .stdout(contains("\nPartial  "))
            .stderr(contains("brx: incomplete scan: 1 warning\n"));
    });
}

#[test]
fn repos_conflicts_with_grouping_and_sections() {
    let dir = fixture(&[("repo/.git/HEAD", ""), ("repo/main.rs", "fn main() {}\n")]);
    for args in [
        &["--repos", "--group-by", "directory"][..],
        &["--repos", "--depth", "2"],
        &["--repos", "--git"],
        &["--repos", "--activity"],
        &["--repos", "--projects"],
    ] {
        brx_cmd(dir.path())
            .args(args)
            .assert()
            .code(2)
            .stdout("")
            .stderr(contains("cannot be used with"));
    }
    // PATH is the only directory a run names.
    brx_cmd(dir.path())
        .args(["--repos", ".", "repo"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(contains("unexpected argument 'repo'"));
}

#[test]
fn repos_sorts_and_lists_those_with_a_commit_since_a_day() {
    let dir = fixture(&[
        ("old/a.rs", "fn a() {}\n"),
        ("recent/b.rs", "fn b() {}\nfn c() {}\nfn d() {}\n"),
        ("big/c.rs", &lines_of_rust(5)),
        ("new/d.rs", "fn e() {}\nfn f() {}\n"),
    ]);
    for (name, days_ago) in [("old", 40), ("recent", 2), ("big", 10), ("new", 0)] {
        if !init(&dir.path().join(name)) {
            return;
        }
        if name != "new" {
            commit_all(&dir.path().join(name), days_ago);
        }
    }
    let order = |args: &[&str]| {
        let report = json(dir.path(), &[&["--repos", "."][..], args].concat());
        let paths = paths(&report, "repositories")
            .into_iter()
            .map(str::to_owned);
        paths.collect::<Vec<_>>()
    };
    assert_eq!(order(&[]), ["big", "new", "old", "recent"]);
    assert_eq!(order(&["--sort", "path"]), order(&[]));
    assert_eq!(order(&["--sort", "total"]), ["big", "recent", "new", "old"]);
    // A repository without commits goes last.
    let latest = ["recent", "big", "old", "new"];
    assert_eq!(order(&["--sort", "last-commit"]), latest);

    let day = git_says(&dir.path().join("big"), &["log", "-1", "--format=%cs"]);
    assert_eq!(order(&["--since", &day]), ["big", "recent"]);
    let since = json(
        dir.path(),
        &["--repos", ".", "--since", &day, "--sort", "total"],
    );
    assert_eq!(totals(&since), [("big", 5), ("recent", 3)]);
    assert_eq!(since["repositories"][0]["percent"], 62.5);
    assert_eq!(
        since["languages"],
        serde_json::json!([{ "name": "Rust", "percent": 100.0 }])
    );
    assert_eq!(
        text(dir.path(), &["--repos", ".", "--since", "2999-01-01"]),
        "No repositories found.\n"
    );
}

#[test]
fn sort_and_since_go_with_repos_and_since_takes_a_day() {
    let dir = fixture(&[("repo/.git/HEAD", ""), ("repo/main.rs", "fn main() {}\n")]);
    for args in [&["--sort", "total"][..], &["--since", "2026-01-01"]] {
        brx_cmd(dir.path())
            .args(args)
            .assert()
            .code(2)
            .stdout("")
            .stderr(contains("--repos"));
    }
    for args in [
        &["--repos", "--since", "2026-02-30"][..],
        &["--repos", "--since", "yesterday"],
        &["--repos", "--sort", "size"],
    ] {
        brx_cmd(dir.path())
            .args(args)
            .assert()
            .code(2)
            .stdout("")
            .stderr(contains("invalid value"));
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
    let report = json(dir.path(), &["-l"]);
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
    let report = json(dir.path(), &["-l"]);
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
        for args in [&[][..], &["-l", "-f", "json"]] {
            let lenient = brx_cmd(dir.path()).args(args).output().unwrap();
            assert!(lenient.status.success());
            let strict = brx_cmd(dir.path())
                .args(args)
                .arg("--strict")
                .output()
                .unwrap();
            assert_eq!(strict.status.code(), Some(3), "{args:?}");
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
    // A run that writes no report fails as it does without --strict.
    brx_cmd(clean.path())
        .args(["--strict", "missing"])
        .assert()
        .code(1)
        .stdout("");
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
            assert_eq!(strict.status.code(), Some(3), "{view:?}");
            assert_eq!(strict.stdout, lenient.stdout, "{view:?}");
            let warnings = String::from_utf8(lenient.stderr).unwrap();
            let expected = format!("{warnings}brx: incomplete scan: 3 warnings\n");
            assert_eq!(String::from_utf8(strict.stderr).unwrap(), expected);
            diagnostics.push(warnings);
        }
        assert_eq!(diagnostics[0], diagnostics[1]);
        assert_eq!(diagnostics[0], diagnostics[2]);

        let detailed = |view: &[&str], unit: &str| {
            let args = [&filters[..], &["-l", "--unit", unit], view].concat();
            json(dir.path(), &args)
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

/// What `git` with `args` prints in `dir`, trimmed, failing the test if it
/// fails.
fn git_says(dir: &Path, args: &[&str]) -> String {
    let output = git(dir, args, 0).unwrap();
    assert_git_succeeded(&output);
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Run `brx` with `args` in `dir`, which must succeed, returning its JSON
/// and what it wrote to stderr.
fn json_and_warnings(dir: &Path, args: &[&str]) -> (Value, String) {
    let output = brx_cmd(dir).args(args).output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{args:?}: {stderr}");
    (serde_json::from_slice(&output.stdout).unwrap(), stderr)
}

/// A directory holding a program named `git` that runs `script` with `sh`,
/// for a search path where it is the only git.
#[cfg(unix)]
fn fake_git(script: &str) -> TempDir {
    use std::os::unix::fs::PermissionsExt;

    let bin = TempDir::new().unwrap();
    let git = bin.path().join("git");
    fs::write(&git, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

#[test]
fn git_summarizes_the_repository_and_the_changes_under_the_directory() {
    let Some(dir) = repository(&[
        ("main.rs", "fn main() {}\n"),
        ("sub/lib.rs", "fn a() {}\nfn b() {}\n"),
    ]) else {
        return;
    };
    commit_all(dir.path(), 3);
    fs::write(dir.path().join("sub/more.rs"), "fn c() {}\n").unwrap();
    assert_git_succeeded(&git(dir.path(), &["add", "--all"], 1).unwrap());
    let ann = ["-c", "user.name=Ann", "-c", "user.email=ann@example.com"];
    let commit = [&ann[..], &["commit", "--message", "more"]].concat();
    assert_git_succeeded(&git(dir.path(), &commit, 1).unwrap());
    // One line changed and one added in a tracked file, one staged file of
    // one line, and one untracked file.
    fs::write(
        dir.path().join("sub/lib.rs"),
        "fn a() {}\nfn x() {}\nfn y() {}\n",
    )
    .unwrap();
    fs::write(dir.path().join("staged.rs"), "fn s() {}\n").unwrap();
    assert_git_succeeded(&git(dir.path(), &["add", "staged.rs"], 0).unwrap());
    fs::write(dir.path().join("sub/new.rs"), "fn n() {}\n").unwrap();

    let branch = git_says(dir.path(), &["symbolic-ref", "--short", "HEAD"]);
    let head = git_says(dir.path(), &["rev-parse", "HEAD"]);
    let day = git_says(dir.path(), &["log", "-1", "--format=%cs"]);
    let report = json(dir.path(), &["--git"]);
    assert_eq!(
        report["git"],
        serde_json::json!({
            "branch": branch,
            "head": head,
            "shallow": false,
            "commits": 2,
            "contributors": 2,
            "last_commit": day,
            "changes": { "insertions": 3, "deletions": 1 },
            "untracked_files": 1
        })
    );
    // Commits, contributors and changes are those under the directory.
    let report = json(dir.path(), &["--git", "sub"]);
    assert_eq!(report["git"]["commits"], 2, "{report}");
    assert_eq!(report["git"]["changes"]["insertions"], 2, "{report}");
    let report = json(dir.path(), &["--git", "sub", "--include", "*.rs"]);
    assert_eq!(report["git"]["untracked_files"], 1, "{report}");

    let text = text(dir.path(), &["--git"]);
    let lines: Vec<_> = text.lines().collect();
    let short = &head[..7];
    assert_eq!(
        lines[2..],
        [
            format!("Branch        {branch} at {short}"),
            format!("History       2 commits by 2 contributors, the last on {day}"),
            String::from("Changes       +3 -1 lines, 1 untracked file"),
        ],
        "{text}"
    );

    // A directory no commit has touched yet.
    fs::create_dir(dir.path().join("quiet")).unwrap();
    fs::write(dir.path().join("quiet/q.rs"), "fn q() {}\n").unwrap();
    let report = json(dir.path(), &["--git", "quiet"]);
    assert_eq!(report["git"]["commits"], 0, "{report}");
    assert_eq!(report["git"]["last_commit"], Value::Null, "{report}");
}

#[test]
fn git_tells_a_detached_head() {
    let Some(dir) = repository(&[("main.rs", "fn main() {}\n")]) else {
        return;
    };
    commit_all(dir.path(), 0);
    assert_git_succeeded(&git(dir.path(), &["checkout", "--detach"], 0).unwrap());
    let head = git_says(dir.path(), &["rev-parse", "HEAD"]);
    let report = json(dir.path(), &["--git"]);
    assert_eq!(report["git"]["branch"], Value::Null, "{report}");
    assert_eq!(report["git"]["head"], head, "{report}");
    assert!(text(dir.path(), &["--git"]).contains(&format!("detached at {}", &head[..7])));
}

#[test]
fn git_and_activity_describe_an_empty_repository_without_a_warning() {
    let Some(dir) = repository(&[("main.rs", "fn main() {}\nfn a() {}\n"), ("b.rs", "\n")]) else {
        return;
    };
    assert_git_succeeded(&git(dir.path(), &["add", "main.rs"], 0).unwrap());
    let branch = git_says(dir.path(), &["symbolic-ref", "--short", "HEAD"]);
    let args = ["-f", "json", "--git", "--activity", "--strict"];
    let (report, stderr) = json_and_warnings(dir.path(), &args);
    assert_eq!(stderr, "");
    assert_eq!(
        report["git"],
        serde_json::json!({
            "branch": branch,
            "head": null,
            "shallow": false,
            "commits": 0,
            "contributors": 0,
            "last_commit": null,
            "changes": { "insertions": 2, "deletions": 0 },
            "untracked_files": 1
        })
    );
    assert_eq!(commits(&report, "weekly_commits"), vec![0; 24]);
    assert!(text(dir.path(), &["--git"]).contains(&format!("{branch}, no commits yet")));
}

#[test]
fn git_says_a_shallow_clone_is_one() {
    let Some(origin) = repository(&[("main.rs", "fn main() {}\n")]) else {
        return;
    };
    commit_all(origin.path(), 2);
    fs::write(origin.path().join("a.rs"), "fn a() {}\n").unwrap();
    commit_all(origin.path(), 1);
    let dir = TempDir::new().unwrap();
    // A local clone ignores `--depth` unless told to clone as from afar.
    let origin = origin.path().to_str().unwrap();
    let clone = ["clone", "--no-local", "--depth", "1", origin, "clone"];
    assert_git_succeeded(&git(dir.path(), &clone, 0).unwrap());

    let clone = dir.path().join("clone");
    let report = json(&clone, &["--git"]);
    assert_eq!(report["git"]["shallow"], true, "{report}");
    assert_eq!(report["git"]["commits"], 1, "{report}");
    assert!(text(&clone, &["--git"]).contains(", shallow clone\n"));
}

#[test]
fn activity_can_be_asked_for_with_any_breakdown() {
    let Some(dir) = repository(&[("src/main.rs", "fn main() {}\n")]) else {
        return;
    };
    commit_all(dir.path(), 0);
    let report = json(dir.path(), &["--activity"]);
    assert_eq!(commits(&report, "weekly_commits")[23], 1);
    assert!(report.get("total").is_none(), "{report}");
    for args in [
        &["--activity", "-l"][..],
        &["--activity", "--group-by", "directory"],
        &["--activity", "--group-by", "directory", "-l"],
    ] {
        let report = json(dir.path(), args);
        assert_eq!(commits(&report, "weekly_commits")[23], 1, "{args:?}");
    }

    let text = text(dir.path(), &["--activity"]);
    assert!(
        text.lines().nth(2).unwrap().starts_with("Activity"),
        "{text}"
    );
}

#[test]
fn git_problems_are_warnings() {
    let Some(dir) = repository(&[("main.rs", "fn main() {}\n")]) else {
        return;
    };
    commit_all(dir.path(), 0);
    let no_programs = dir.path().join("no-programs");
    let run = |args: &[&str]| {
        brx_cmd(dir.path())
            .args(args)
            .env("PATH", &no_programs)
            .output()
            .unwrap()
    };
    let output = run(&["--git", "--activity", "-l", "-f", "json"]);
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(stderr, "brx: warning: .: git is not installed\n");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report.get("git").is_none(), "{report}");
    assert!(report.get("activity").is_none(), "{report}");
    assert_eq!(report["warnings"][0]["kind"], "git", "{report}");
    assert_eq!(report["warnings"][0]["path"], ".", "{report}");
    assert_eq!(names(&report), ["Rust"]);

    for section in ["--git", "--activity"] {
        let output = run(&[section, "--strict"]);
        assert_eq!(output.status.code(), Some(3), "{section}");
        assert!(
            String::from_utf8(output.stdout)
                .unwrap()
                .starts_with("Rust")
        );
    }
    // Nothing else asks git, so nothing else can warn about it.
    let output = run(&["-l", "--strict"]);
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
}

#[test]
fn git_warns_outside_a_repository() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    for section in ["--git", "--activity"] {
        let (report, stderr) = json_and_warnings(dir.path(), &[section, "-l", "-f", "json"]);
        assert_eq!(stderr, "brx: warning: .: not in a git repository\n");
        assert_eq!(report["warnings"][0]["kind"], "git", "{report}");
        assert!(report.get(&section[2..]).is_none(), "{report}");
    }
}

#[cfg(unix)]
#[test]
fn git_warns_with_what_a_failing_git_said() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    let bin = fake_git("echo 'fatal: something broke' >&2; exit 128");
    let output = brx_cmd(dir.path())
        .args(["--git", "--activity"])
        .env("PATH", bin.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.starts_with("brx: warning: .: git "), "{stderr}");
    assert!(
        stderr.ends_with(" failed: fatal: something broke\n"),
        "{stderr}"
    );
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
}

#[cfg(unix)]
#[test]
fn git_runs_only_when_something_asks_for_it() {
    let dir = fixture(&[
        ("main.rs", "fn main() {}\n"),
        ("ws/repo/.git/HEAD", "ref: refs/heads/main\n"),
        ("ws/repo/main.rs", "fn main() {}\n"),
    ]);
    let ran = dir.path().join("git-ran");
    // The search path holds no other program, not even `touch`.
    let bin = fake_git(&format!(": > '{}'; exit 1", ran.display()));
    let runs_git = |args: &[&str]| {
        let _ = fs::remove_file(&ran);
        let output = brx_cmd(dir.path())
            .args(args)
            .env("PATH", bin.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        ran.exists()
    };
    assert!(!runs_git(&[]));
    assert!(!runs_git(&["-l"]));
    assert!(!runs_git(&["--projects", "--group-by", "directory", "-l"]));
    assert!(runs_git(&["--activity"]));
    assert!(runs_git(&["--git"]));
    assert!(runs_git(&["--repos", "ws"]));
}

/// The projects of a report, each as its path, build tool and manifest.
fn projects(report: &Value) -> Vec<(&str, &str, &str)> {
    report["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|project| {
            let field = |name: &str| project[name].as_str().unwrap();
            (field("path"), field("build_tool"), field("manifest"))
        })
        .collect()
}

#[test]
fn projects_name_the_manifest_behind_each_result() {
    let dir = fixture(&[
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/core\"]\n\n[workspace.package]\nlicense = \"MIT\"\n",
        ),
        (
            "crates/core/Cargo.toml",
            "[package]\nname = \"core\"\nlicense.workspace = true\n",
        ),
        ("crates/core/src/lib.rs", "pub fn a() {}\n"),
        (
            "web/package.json",
            r#"{ "name": "site", "license": "ISC", "dependencies": { "next": "15", "react": "19" } }"#,
        ),
        ("web/pnpm-lock.yaml", "lockfileVersion: '9.0'\n"),
        (
            "web/node_modules/left-pad/package.json",
            r#"{ "name": "left-pad" }"#,
        ),
        ("infra/main.tf", "terraform {}\n"),
        ("infra/vars.tf", "variable \"a\" {}\n"),
        ("Dockerfile", "FROM scratch\n"),
        ("compose.yaml", "services: {}\n"),
        ("svc/go.mod", "module example.com/svc\n\ngo 1.23\n"),
        ("ignored/package.json", r#"{ "name": "ignored" }"#),
        (".gitignore", "ignored/\n"),
    ]);
    let report = json(dir.path(), &["--projects", "-l"]);
    assert_eq!(
        projects(&report),
        [
            (".", "Cargo", "Cargo.toml"),
            (".", "Docker Compose", "compose.yaml"),
            ("crates/core", "Cargo", "crates/core/Cargo.toml"),
            ("infra", "Terraform", "infra/main.tf"),
            ("svc", "Go", "svc/go.mod"),
            ("web", "pnpm", "web/package.json"),
        ],
        "{report}"
    );
    let core = &report["projects"][2];
    assert_eq!(core["name"], "core", "{report}");
    assert_eq!(core["license"], "MIT", "{report}");
    assert_eq!(core["evidence"]["license"], "Cargo.toml", "{report}");
    let web = &report["projects"][5];
    assert_eq!(web["ecosystem"], "npm", "{report}");
    assert_eq!(web["framework"], "Next.js", "{report}");
    assert_eq!(
        web["evidence"]["build_tool"], "web/pnpm-lock.yaml",
        "{report}"
    );
    assert_eq!(report["projects"][4]["name"], "example.com/svc", "{report}");

    // Without -l, the evidence is left out; the totals are unchanged.
    let plain = json(dir.path(), &["--projects"]);
    assert!(plain["projects"][0].get("manifest").is_none(), "{plain}");
    assert!(plain["projects"][0].get("evidence").is_none(), "{plain}");
    let without = json(dir.path(), &["-l"]);
    assert_eq!(report["total"], without["total"]);
    assert!(without.get("projects").is_none(), "{without}");

    let text = text(dir.path(), &["--projects", "--group-by", "directory"]);
    assert!(text.contains("\n\nProjects  "), "{text}");
    assert!(text.contains("  web          pnpm "), "{text}");
}

/// Tag the commit HEAD names in `dir` as `name`.
fn tag(dir: &Path, name: &str) {
    assert_git_succeeded(&git(dir, &["tag", name], 0).unwrap());
}

/// Write `files` (path, contents) under `dir`.
fn write(dir: &Path, files: &[(&str, &str)]) {
    for (path, contents) in files {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
}

/// Each row of a comparison's `rows` array as its `key` and its change.
fn changes<'r>(report: &'r Value, rows: &str, key: &str) -> Vec<(&'r str, i64)> {
    let rows = report[rows].as_array().unwrap().iter();
    rows.map(|row| (row[key].as_str().unwrap(), row["change"].as_i64().unwrap()))
        .collect()
}

/// A comparison's summary of the files that changed, as written.
fn files(added: u64, removed: u64, modified: u64, renamed: u64) -> Value {
    serde_json::json!({
        "added": added,
        "removed": removed,
        "modified": modified,
        "renamed": renamed
    })
}

/// A repository whose one commit holds files that every rule for choosing
/// and classifying them applies to, and whose working tree holds nothing
/// else.
fn clean_repository() -> Option<TempDir> {
    let dir = repository(&[
        ("main.rs", "fn main() {}\n"),
        ("README.md", "# x\n\ntext\n"),
        ("Cargo.lock", "# generated\n"),
        (".hidden/tool.py", "x = 1\n"),
        (".config.rb", "x = 1\n"),
        ("src/lib.rs", "pub fn a() {}\npub fn b() {}\n"),
        ("src/gen.rs", "// @generated\nfn g() {}\n"),
        ("src/blob.rs", "fn x() {}\0\n"),
        ("src/deep/er/mod.rs", "mod x;\n"),
        ("src/deep/er/tracked.tmp.rs", "tracked though ignored\n"),
        ("src/deep/.gitignore", "*.tmp.rs\n"),
        ("src/page.tpl", "<p>\n</p>\n"),
        ("src/.gitattributes", "*.tpl linguist-language=HTML\n"),
        ("web/app.ts", "let a = 1;\nlet b = 2;\nlet c = 3;\n"),
        ("web/node_modules/x/index.js", "x\n"),
        ("web/notes.md", "kept by .ignore\n"),
        ("web/.ignore", "!notes.md\n"),
        ("docs/api.rs", "fn doc() {}\n"),
        ("odd/file.xyz", "?\n"),
        ("odd/run", "#!/usr/bin/env python3\nprint(1)\n"),
        (
            ".gitignore",
            "/target/\n*.log\nnotes.md\n/build/*\n!/build/keep/\n",
        ),
        (
            ".gitattributes",
            "docs/** linguist-documentation\n*.md linguist-detectable\n",
        ),
        ("build/keep/in.rs", "fn kept() {}\n"),
    ])?;
    let path = dir.path();
    // Ignored files that are tracked count on neither side.
    let tracked = ["src/deep/er/tracked.tmp.rs", "web/notes.md"];
    let add = [
        &["add", "--all"][..],
        &[&["add", "--force"][..], &tracked].concat(),
    ];
    for args in add {
        assert_git_succeeded(&git(path, args, 2).unwrap());
    }
    assert_git_succeeded(&git(path, &["commit", "--message", "first"], 2).unwrap());
    assert_eq!(git_says(path, &["status", "--porcelain"]), "");
    Some(dir)
}

/// Option sets that change which files are chosen, covered or how they
/// are measured and grouped.
const VIEWS: [&[&str]; 12] = [
    &[],
    &["--unit", "bytes"],
    &["--unit", "files"],
    &["--all-languages"],
    &["--language", "markdown", "--language", "rust"],
    &["--hidden"],
    &["--no-ignore"],
    &["--include", "*.rs", "--include", "web/**"],
    &["--exclude", "src", "--exclude", "*.ts"],
    &["--group-by", "directory"],
    &["--depth", "2", "--unit", "files"],
    &["--hidden", "--no-ignore", "--all-languages", "--depth", "3"],
];

#[test]
fn comparing_a_clean_tree_with_its_commit_finds_no_change() {
    let Some(dir) = clean_repository() else {
        return;
    };
    let check = |view: &[&str]| {
        for path in [".", "src", "src/deep", "web", "build"] {
            let args = [&["--compare", "HEAD", "-l", path][..], view].concat();
            let report = json(dir.path(), &args);
            let context = format!("{args:?}: {report}");
            assert_eq!(report["report"], "comparison", "{context}");
            assert_eq!(report["change"], 0, "{context}");
            assert_eq!(report["files"], files(0, 0, 0, 0), "{context}");
            assert_eq!(report["changed_files"], serde_json::json!([]), "{context}");
            assert_eq!(report["before"], report["after"], "{context}");
            assert_eq!(report["warnings"], serde_json::json!([]), "{context}");
            let (rows, key) = match report.get("directories") {
                Some(_) => ("directories", "path"),
                None => ("languages", "name"),
            };
            let rows = changes(&report, rows, key);
            assert!(rows.iter().all(|&(_, change)| change == 0), "{context}");
            // Each side is the scan of the directory with the same options.
            let scan = json(dir.path(), &[&["-l", path][..], view].concat());
            assert_eq!(report["after"]["total"], scan["total"], "{context}");
            let skipped = &report["after"]["skipped_files"];
            assert_eq!(skipped, &scan["skipped_files"], "{context}");
            let unrecognized = &report["after"]["unrecognized_files"];
            assert_eq!(unrecognized, &scan["unrecognized_files"], "{context}");
        }
    };
    // `--no-ignore` sets the ignore rules aside, and so does `--include`
    // for the files it names: those views go first, while no file is
    // ignored.
    let sets_aside = |view: &[&str]| view.contains(&"--no-ignore") || view.contains(&"--include");
    let (unignoring, ignoring): (Vec<_>, Vec<_>) = VIEWS.iter().partition(|view| sets_aside(view));
    assert!(!unignoring.is_empty() && !ignoring.is_empty());
    unignoring.into_iter().for_each(&check);
    // Ignored files that are not tracked leave the tree clean, for a scan
    // that honors the ignore rules.
    write(
        dir.path(),
        &[
            ("target/debug/out.rs", "fn built() {}\n"),
            ("trace.log", "noise\n"),
            ("build/out.rs", "fn out() {}\n"),
        ],
    );
    assert_eq!(git_says(dir.path(), &["status", "--porcelain"]), "");
    ignoring.into_iter().for_each(check);
    // Without the ignore rules, the ignored files are files like any other.
    let unignored = json(dir.path(), &["--compare", "HEAD", "--no-ignore"]);
    assert_eq!(unignored["files"], files(2, 0, 0, 0));
    assert_eq!(unignored["change"], 2);
    // The fixture is not empty where it matters.
    let report = json(dir.path(), &["--compare", "HEAD", "-l"]);
    let names: Vec<_> = changes(&report, "languages", "name");
    let expected = ["HTML", "Markdown", "Python", "Rust", "TypeScript"].map(|name| (name, 0));
    assert_eq!(names, expected);
    assert_eq!(report["before"]["total"]["files"], 9);
    assert_eq!(report["before"]["skipped_files"], skipped(1, 2, 1, 1));
    assert_eq!(report["before"]["unrecognized_files"], 1);

    let text = text(dir.path(), &["--compare", "HEAD"]);
    let head = git_says(dir.path(), &["rev-parse", "--short=7", "HEAD"]);
    let day = git_says(dir.path(), &["log", "-1", "--format=%cs"]);
    assert_eq!(
        text,
        format!(
            "HTML        0 lines\n\
             Markdown    0 lines\n\
             Python      0 lines\n\
             Rust        0 lines\n\
             TypeScript  0 lines\n\
             \n\
             Since       HEAD at {head}, {day}\n\
             Total       0 lines\n\
             Files       none changed\n"
        )
    );
}

/// A repository with one commit, tagged `v1`, and a working tree that has
/// since edited a file, deleted one, moved one, and added one, with another
/// staged.
fn changed_repository() -> Option<TempDir> {
    let dir = repository(&[
        ("a.rs", "fn a() {}\nfn b() {}\nfn c() {}\n"),
        ("b.rs", "fn d() {}\nfn e() {}\n"),
        ("gone.py", "a = 1\nb = 2\nc = 3\nd = 4\n"),
        ("old/name.rs", "mod a;\nmod b;\nmod c;\nmod d;\nmod e;\n"),
        ("keep.css", "a {}\n"),
        ("notes.md", "notes\n"),
    ])?;
    let path = dir.path();
    commit_all(path, 3);
    tag(path, "v1");
    write(
        path,
        &[
            (
                "a.rs",
                "fn a() {}\nfn b() {}\nfn c() {}\nfn x() {}\nfn y() {}\n",
            ),
            ("new.go", "package new\n\n"),
            ("staged.rs", "fn s() {}\n"),
            ("notes.md", "notes\nmore\n"),
        ],
    );
    assert_git_succeeded(&git(path, &["add", "staged.rs"], 0).unwrap());
    fs::remove_file(path.join("gone.py")).unwrap();
    fs::create_dir(path.join("new")).unwrap();
    fs::rename(path.join("old/name.rs"), path.join("new/name.rs")).unwrap();
    Some(dir)
}

#[test]
fn comparing_tells_edits_additions_deletions_and_renames() {
    use serde_json::json;

    let Some(dir) = changed_repository() else {
        return;
    };
    let report = json(dir.path(), &["--compare", "v1"]);
    assert_eq!(report["unit"], "lines");
    assert_eq!(report["reference"]["name"], "v1");
    let head = git_says(dir.path(), &["rev-parse", "HEAD"]);
    assert_eq!(report["reference"]["commit"], head.as_str());
    let day = git_says(dir.path(), &["log", "-1", "--format=%cs"]);
    assert_eq!(report["reference"]["date"], day.as_str());
    assert_eq!(
        changes(&report, "languages", "name"),
        [("Python", -4), ("Rust", 3), ("Go", 2), ("CSS", 0)]
    );
    assert_eq!(report["change"], 1);
    assert_eq!(report["files"], files(2, 1, 1, 1));
    // Without `-l`, that is all there is.
    for detail in ["changed_files", "before", "after", "warnings"] {
        assert!(report.get(detail).is_none(), "{detail}: {report}");
    }
    assert_eq!(
        report["languages"][0],
        json!({ "name": "Python", "change": -4 })
    );

    let detailed = json(dir.path(), &["--compare", "v1", "-l"]);
    assert_eq!(
        detailed["languages"][1],
        json!({
            "name": "Rust",
            "change": 3,
            "kind": "programming",
            "before": { "files": 3, "lines": 10, "bytes": 85 },
            "after": { "files": 4, "lines": 13, "bytes": 115 }
        })
    );
    let file = |path: &str, status: &str, language: &str, change: i64| {
        json!({ "path": path, "status": status, "previous_path": null,
                "language": language, "change": change })
    };
    let mut moved = file("new/name.rs", "renamed", "Rust", 0);
    moved["previous_path"] = json!("old/name.rs");
    assert_eq!(
        detailed["changed_files"],
        json!([
            file("a.rs", "modified", "Rust", 2),
            file("gone.py", "removed", "Python", -4),
            file("new.go", "added", "Go", 2),
            moved,
            file("staged.rs", "added", "Rust", 1),
        ])
    );
    assert_eq!(detailed["before"]["total"]["lines"], 15);
    assert_eq!(detailed["after"]["total"]["lines"], 16);

    // Other units measure the same changes.
    let by_files = json(dir.path(), &["--compare", "v1", "--unit", "files", "-l"]);
    assert_eq!(
        changes(&by_files, "languages", "name"),
        [("Go", 1), ("Python", -1), ("Rust", 1), ("CSS", 0)]
    );
    assert_eq!(by_files["change"], 1);
    assert_eq!(by_files["changed_files"][0]["change"], 0);
    assert_eq!(by_files["changed_files"][1]["change"], -1);
    // What a report covers decides which files it counts as changed.
    let prose = json(
        dir.path(),
        &["--compare", "v1", "--language", "markdown", "-l"],
    );
    assert_eq!(changes(&prose, "languages", "name"), [("Markdown", 1)]);
    assert_eq!(prose["files"], files(0, 0, 1, 0));
    assert_eq!(prose["changed_files"][0]["path"], "notes.md");

    let by_directory = json(
        dir.path(),
        &["--compare", "v1", "--group-by", "directory", "-l"],
    );
    assert_eq!(by_directory["report"], "comparison");
    assert_eq!(by_directory["depth"], 1);
    assert_eq!(
        changes(&by_directory, "directories", "path"),
        [("new", 5), ("old", -5), (".", 1)]
    );
    assert_eq!(by_directory["change"], detailed["change"]);
    assert_eq!(by_directory["before"], detailed["before"]);
    assert_eq!(by_directory["after"], detailed["after"]);
    assert_eq!(by_directory["files"], detailed["files"]);
    assert_eq!(
        by_directory["directories"][2]["languages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| (
                row["name"].as_str().unwrap(),
                row["change"].as_i64().unwrap()
            ))
            .collect::<Vec<_>>(),
        [("Python", -4), ("Rust", 3), ("Go", 2), ("CSS", 0)]
    );
}

#[test]
fn comparing_prints_each_change_then_the_total_and_the_files() {
    let Some(dir) = changed_repository() else {
        return;
    };
    let head = git_says(dir.path(), &["rev-parse", "--short=7", "HEAD"]);
    let day = git_says(dir.path(), &["log", "-1", "--format=%cs"]);
    let bar = |cells: usize| "█".repeat(cells);
    let pad = |cells: usize| " ".repeat(24 - cells);
    assert_eq!(
        text(dir.path(), &["--compare", "v1"]),
        format!(
            "Python  -4 lines  {}▋\n\
             Rust    +3 lines  {}\n\
             Go      +2 lines  {}▍\n\
             CSS      0 lines\n\
             \n\
             Since   v1 at {head}, {day}\n\
             Total   +1 line\n\
             Files   2 added, 1 removed, 1 modified, 1 renamed\n",
            bar(10),
            bar(8),
            bar(5)
        )
    );
    assert_eq!(
        text(dir.path(), &["--compare", "v1", "-l"]),
        format!(
            "Python  -4 lines  {}▋{}   4 →  0\n\
             Rust    +3 lines  {}{}  10 → 13\n\
             Go      +2 lines  {}▍{}   0 →  2\n\
             CSS      0 lines  {}   1 →  1\n\
             \n\
             Since   v1 at {head}, {day}\n\
             Total   +1 line, 15 → 16\n\
             Files   2 added, 1 removed, 1 modified, 1 renamed\n",
            bar(10),
            pad(11),
            bar(8),
            pad(8),
            bar(5),
            pad(6),
            pad(0)
        )
    );
}

#[test]
fn comparing_reads_each_side_by_its_own_rules() {
    let Some(dir) = repository(&[
        ("page.tpl", "<p>\n</p>\n"),
        ("gen/out.rs", "fn a() {}\nfn b() {}\nfn c() {}\n"),
        ("scratch/x.rs", "fn x() {}\n"),
        ("lib/vendor/dep.c", "int x;\n"),
        ("main.rs", "fn main() {}\n"),
        (".gitignore", "scratch/\n"),
        (
            ".gitattributes",
            "*.tpl linguist-language=HTML\ngen/** linguist-generated\n",
        ),
    ]) else {
        return;
    };
    let path = dir.path();
    assert_git_succeeded(&git(path, &["add", "--all", "--force"], 1).unwrap());
    assert_git_succeeded(&git(path, &["commit", "--message", "first"], 1).unwrap());
    // Nothing but the rules changes: no file's contents do.
    write(
        path,
        &[
            (".gitignore", "main.rs\n"),
            (
                ".gitattributes",
                "*.tpl linguist-language=Go\nlib/vendor/** -linguist-vendored\n",
            ),
        ],
    );
    let report = json(path, &["--compare", "HEAD", "-l"]);
    assert_eq!(
        changes(&report, "languages", "name"),
        [("Rust", 3), ("Go", 2), ("HTML", -2), ("C", 1)]
    );
    assert_eq!(report["before"]["skipped_files"], skipped(0, 1, 1, 0));
    assert_eq!(report["after"]["skipped_files"], skipped(0, 0, 0, 0));
    assert_eq!(report["files"], files(3, 1, 1, 0));
    let statuses: Vec<_> = report["changed_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            let field = |name: &str| file[name].as_str().unwrap();
            (field("path"), field("status"), field("language"))
        })
        .collect();
    assert_eq!(
        statuses,
        [
            ("gen/out.rs", "added", "Rust"),
            ("lib/vendor/dep.c", "added", "C"),
            ("main.rs", "removed", "Rust"),
            ("page.tpl", "modified", "Go"),
            ("scratch/x.rs", "added", "Rust"),
        ]
    );
}

#[test]
fn comparing_measures_growth_from_nothing_and_back() {
    let Some(dir) = repository(&[("README.md", "# x\n")]) else {
        return;
    };
    let path = dir.path();
    commit_all(path, 2);
    tag(path, "empty");
    write(
        path,
        &[
            ("src/lib.rs", "fn a() {}\nfn b() {}\n"),
            ("src/app.py", "a = 1\n"),
        ],
    );
    commit_all(path, 1);
    tag(path, "full");
    fs::remove_dir_all(path.join("src")).unwrap();
    fs::create_dir(path.join("src")).unwrap();

    // From a commit with nothing to count, in the whole tree and in a
    // directory the commit did not have.
    for root in [".", "src"] {
        let grown = json(path, &["--compare", "empty", "-l", root]);
        assert_eq!(grown["change"], 0, "{root}");
        assert_eq!(grown["languages"], serde_json::json!([]), "{root}");
    }
    commit_all(path, 0);
    write(path, &[("src/lib.rs", "fn a() {}\nfn b() {}\n")]);
    let grown = json(path, &["--compare", "empty", "-l", "src"]);
    assert_eq!(changes(&grown, "languages", "name"), [("Rust", 2)]);
    assert_eq!(
        grown["before"]["total"],
        serde_json::json!({ "files": 0, "lines": 0, "bytes": 0 })
    );
    assert_eq!(grown["files"], files(1, 0, 0, 0));
    // And down to nothing from a commit that had it all.
    fs::remove_file(path.join("src/lib.rs")).unwrap();
    let shrunk = json(path, &["--compare", "full"]);
    assert_eq!(
        changes(&shrunk, "languages", "name"),
        [("Rust", -2), ("Python", -1)]
    );
    assert_eq!(shrunk["change"], -3);
    assert_eq!(shrunk["files"], files(0, 2, 0, 0));
    let text = text(path, &["--compare", "empty", "src"]);
    assert!(
        text.starts_with("No recognized source files.\n\nSince  empty at "),
        "{text}"
    );
}

/// Every file under `dir`, the repository's own included, with when it was
/// last written and what it holds.
fn state(dir: &Path) -> Vec<(std::path::PathBuf, SystemTime, Vec<u8>)> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            if metadata.is_dir() {
                pending.push(path);
            } else {
                let contents = fs::read(&path).unwrap();
                found.push((path, metadata.modified().unwrap(), contents));
            }
        }
    }
    found.sort();
    found
}

#[test]
fn comparing_leaves_the_index_and_the_working_tree_as_they_were() {
    let Some(dir) = changed_repository() else {
        return;
    };
    let path = dir.path();
    commit_all(path, 1);
    // Staged, unstaged, untracked and ignored changes, all at once.
    write(
        path,
        &[
            ("a.rs", "fn rewritten() {}\n"),
            ("staged.rs", "fn s() {}\nfn t() {}\n"),
            ("untracked.rs", "fn u() {}\n"),
            (".gitignore", "*.log\n"),
            ("debug.log", "noise\n"),
        ],
    );
    assert_git_succeeded(&git(path, &["add", "staged.rs"], 0).unwrap());
    fs::write(path.join("staged.rs"), "fn s() {}\nfn t() {}\nfn u() {}\n").unwrap();
    let status = [
        "status",
        "--porcelain=v1",
        "--ignored",
        "--untracked-files=all",
    ];
    // Reading the status may refresh the index: do it before taking stock.
    let before_status = git_says(path, &status);
    let before = state(path);
    assert!(before.iter().any(|(file, ..)| file.ends_with(".git/index")));

    for args in [
        &["--compare", "v1"][..],
        &["--compare", "HEAD", "-l", "-f", "json"],
        &[
            "--compare",
            "HEAD~1",
            "--group-by",
            "directory",
            "--hidden",
            "--no-ignore",
        ],
        &["--compare", "v1", "--compare", "HEAD", "-l"],
        &["--compare", "v1", "old"],
    ] {
        let output = brx_cmd(path).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(state(path) == before, "{args:?} changed the repository");
    }
    // A comparison that fails writes nothing either.
    brx_cmd(path).args(["--compare", "nope"]).assert().failure();
    assert!(state(path) == before);
    assert_eq!(git_says(path, &status), before_status);
}

#[test]
fn comparing_fails_when_the_commit_cannot_be_read() {
    let Some(dir) = repository(&[("main.rs", "fn main() {}\n")]) else {
        return;
    };
    let fails = |dir: &Path, args: &[&str], why: &str| {
        let output = brx_cmd(dir).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "", "{args:?}");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            format!("brx: {why}\n")
        );
    };
    // No commits yet.
    fails(
        dir.path(),
        &["--compare", "HEAD"],
        "could not compare with HEAD: no such commit",
    );
    commit_all(dir.path(), 0);
    for name in ["nope", "HEAD~1", "HEAD:main.rs", "HEAD^{tree}"] {
        let why = format!("could not compare with {name}: no such commit");
        fails(dir.path(), &["--compare", name, "-f", "json"], &why);
    }
    // Every commit is checked before any is read.
    let why = "could not compare with v9: no such commit";
    fails(dir.path(), &["--compare", "HEAD", "--compare", "v9"], why);
    // A value that git would read as an option names no commit.
    fails(
        dir.path(),
        &["--compare=--all"],
        "could not compare with --all: no such commit",
    );
    fails(
        dir.path(),
        &["--compare", "HEAD", "missing"],
        "missing is not a directory",
    );

    let outside = fixture(&[("main.rs", "fn main() {}\n")]);
    let why = "could not compare with HEAD: not in a git repository";
    fails(outside.path(), &["--compare", "HEAD"], why);
    fails(
        outside.path(),
        &["--compare", "HEAD", "--compare", "HEAD"],
        why,
    );
}

#[cfg(unix)]
#[test]
fn comparing_fails_with_what_git_said_or_without_git() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    let run = |bin: &Path| {
        let output = brx_cmd(dir.path())
            .args(["--compare", "HEAD"])
            .env("PATH", bin)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "");
        String::from_utf8(output.stderr).unwrap()
    };
    let empty = TempDir::new().unwrap();
    assert_eq!(
        run(empty.path()),
        "brx: could not compare with HEAD: git is not installed\n"
    );
    let bin = fake_git("echo 'fatal: something broke' >&2; exit 128");
    assert_eq!(
        run(bin.path()),
        "brx: could not compare with HEAD: git rev-parse failed: fatal: something broke\n"
    );
}

#[test]
fn comparing_takes_no_overview_and_no_sections() {
    let dir = fixture(&[("main.rs", "fn main() {}\n")]);
    for option in ["--repos", "--git", "--activity", "--projects"] {
        brx_cmd(dir.path())
            .args(["--compare", "HEAD", option])
            .assert()
            .code(2)
            .stderr(contains("cannot be used with"));
    }
}

#[test]
fn comparing_warns_about_either_side_and_strict_fails_after_the_report() {
    let Some(dir) = repository(&[
        ("main.rs", "fn main() {}\n"),
        ("sub/lib.rs", "fn a() {}\n"),
        ("sub/.gitattributes", "{a linguist-vendored\n"),
    ]) else {
        return;
    };
    let path = dir.path();
    commit_all(path, 1);
    tag(path, "v1");
    write(
        path,
        &[("sub/.gitattributes", ""), ("sub/.gitignore", "[z-a]\n")],
    );
    let output = brx_cmd(path)
        .args(["--compare", "v1", "-l", "-f", "json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    let lines: Vec<_> = stderr.lines().collect();
    assert_eq!(lines.len(), 2, "{stderr}");
    assert!(lines[0].starts_with("brx: warning: "), "{stderr}");
    assert!(lines[0].contains(".gitignore"), "{stderr}");
    // A file of the commit is named as git names it.
    assert!(
        lines[1].starts_with("brx: warning: v1:sub/.gitattributes: line 1: "),
        "{stderr}"
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let warnings = report["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 2, "{report}");
    assert_eq!(warnings[0]["kind"], "ignore_rule");
    assert_eq!(warnings[1]["kind"], "attributes");
    assert_eq!(warnings[1]["path"], "v1:sub/.gitattributes");
    assert_eq!(report["change"], 0);

    for args in [
        &["--compare", "v1"][..],
        &["--compare", "v1", "--compare", "HEAD"],
    ] {
        let strict = brx_cmd(path).args(args).arg("--strict").output().unwrap();
        assert_eq!(strict.status.code(), Some(3), "{args:?}");
        let stderr = String::from_utf8(strict.stderr).unwrap();
        assert!(
            stderr.ends_with("brx: incomplete scan: 2 warnings\n") || args.len() > 2,
            "{stderr}"
        );
        assert!(stderr.ends_with(" warnings\n"), "{stderr}");
        let stdout = String::from_utf8(strict.stdout).unwrap();
        assert!(stdout.contains("lines"), "{stdout}");
    }
}

#[test]
fn comparing_leaves_out_the_repositories_below() {
    let Some(dir) = repository(&[("main.rs", "fn main() {}\n")]) else {
        return;
    };
    let path = dir.path();
    commit_all(path, 1);
    // A clone, a submodule or a linked worktree: a directory with a `.git`.
    write(
        path,
        &[
            ("clone/.git/HEAD", "ref: refs/heads/main\n"),
            ("clone/lib.rs", "fn a() {}\nfn b() {}\n"),
            ("deep/module/.git", "gitdir: ../../.git/modules/module\n"),
            ("deep/module/lib.rs", "fn c() {}\n"),
            ("deep/own.rs", "fn d() {}\n"),
        ],
    );
    // A scan counts them, as it always did.
    assert_eq!(json(path, &["-l"])["total"]["lines"], 5);
    let report = json(path, &["--compare", "HEAD", "-l"]);
    assert_eq!(report["after"]["total"]["lines"], 2);
    assert_eq!(report["change"], 1);
    assert_eq!(report["files"], files(1, 0, 0, 0));
    assert_eq!(report["changed_files"][0]["path"], "deep/own.rs");
    let trend = json(path, &["--compare", "HEAD", "--compare", "HEAD"]);
    assert_eq!(trend["points"][2]["total"], 2);
}

#[test]
fn comparing_with_several_commits_is_a_trend() {
    use serde_json::json;

    let Some(dir) = repository(&[("main.rs", "fn main() {}\n"), ("docs.md", "# x\n")]) else {
        return;
    };
    let path = dir.path();
    commit_all(path, 9);
    tag(path, "v1");
    write(
        path,
        &[
            ("lib.py", "a = 1\nb = 2\nc = 3\n"),
            ("src/a.rs", "mod a;\n"),
        ],
    );
    commit_all(path, 5);
    tag(path, "v2");
    fs::remove_file(path.join("lib.py")).unwrap();
    write(path, &[("src/b.rs", "mod b;\nmod c;\n")]);

    let id = |name: &str| git_says(path, &["rev-parse", name]);
    let day = |name: &str| git_says(path, &["log", "-1", "--format=%cs", name]);
    let report = json(path, &["--compare", "v1", "--compare", "v2"]);
    assert_eq!(
        report,
        json!({
            "schema_version": 1,
            "report": "trend",
            "unit": "lines",
            "points": [
                { "reference": "v1", "commit": id("v1"), "date": day("v1"),
                  "language": "Rust", "total": 1 },
                { "reference": "v2", "commit": id("v2"), "date": day("v2"),
                  "language": "Python", "total": 5 },
                { "reference": null, "commit": null, "date": null,
                  "language": "Rust", "total": 4 }
            ]
        })
    );
    // The commits come in the order given, and may repeat.
    let backwards = json(
        path,
        &["--compare", "v2", "--compare", "v1", "--compare", "v2"],
    );
    let totals: Vec<_> = backwards["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|point| point["total"].as_u64().unwrap())
        .collect();
    assert_eq!(totals, [5, 1, 5, 4]);

    let detailed = json(
        path,
        &[
            "--compare",
            "v1",
            "--compare",
            "v2",
            "-l",
            "--unit",
            "files",
            "--all-languages",
        ],
    );
    assert_eq!(detailed["unit"], "files");
    assert_eq!(detailed["warnings"], json!([]));
    let then = &detailed["points"][1];
    assert_eq!(
        (&then["total"], &then["files"], &then["lines"]),
        (&json!(4), &json!(4), &json!(6))
    );
    let languages: Vec<_> = then["languages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["name"].as_str().unwrap(),
                row["files"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(languages, [("Rust", 2), ("Markdown", 1), ("Python", 1)]);
    // Grouping by directory does not apply to totals.
    let grouped = json(
        path,
        &["--compare", "v1", "--compare", "v2", "--depth", "2"],
    );
    assert_eq!(grouped, report);
    // A trend in one directory reads only what was in it.
    let inside = json(path, &["--compare", "v1", "--compare", "v2", "src"]);
    let totals: Vec<_> = inside["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|point| (point["total"].as_u64().unwrap(), point["language"].as_str()))
        .collect();
    assert_eq!(totals, [(0, None), (1, Some("Rust")), (3, Some("Rust"))]);

    let fifth = "█".repeat(4);
    assert_eq!(
        text(path, &["--compare", "v1", "--compare", "v2"]),
        format!(
            "v1   {}  1 line       {fifth}▊\n\
             v2   {}  5 lines  +4  {}\n\
             now              4 lines  -1  {}▎\n",
            day("v1"),
            day("v2"),
            "█".repeat(24),
            "█".repeat(19)
        )
    );
}

#[cfg(target_os = "linux")]
#[test]
fn narrow_terminals_fit_comparisons_and_trends() {
    let Some(dir) = changed_repository() else {
        return;
    };
    let Some(wide) = text_in_terminal(dir.path(), 200, "--compare v1 -l") else {
        eprintln!("skipped: script is not installed");
        return;
    };
    assert!(wide.lines().next().unwrap().ends_with("4 →  0"), "{wide}");
    // The longest label, the change and the narrowest bar.
    let narrowest = "Python  -4 lines  ".len() + 8;
    for columns in narrowest..=64 {
        let stdout = text_in_terminal(dir.path(), columns, "--compare v1 -l").unwrap();
        let rows: Vec<_> = stdout.lines().take(4).collect();
        assert!(
            rows.iter().all(|row| row.chars().count() <= columns),
            "{columns}: {stdout}"
        );
        assert!(
            rows[0].starts_with("Python  -4 lines  █"),
            "{columns}: {stdout}"
        );
    }
    let narrow = text_in_terminal(dir.path(), narrowest, "--compare v1 -l").unwrap();
    let rows: Vec<_> = narrow.lines().take(4).collect();
    assert!(rows.iter().all(|row| !row.contains('→')), "{narrow}");

    let trend = "--compare v1 --compare HEAD";
    let wide = text_in_terminal(dir.path(), 200, trend).unwrap();
    assert_eq!(wide.lines().count(), 3, "{wide}");
    let narrowest = "HEAD  15 lines      ".len() + 8;
    for columns in narrowest..=64 {
        let stdout = text_in_terminal(dir.path(), columns, trend).unwrap();
        assert_eq!(stdout.lines().count(), 3, "{columns}: {stdout}");
        for line in stdout.lines() {
            assert!(line.chars().count() <= columns, "{columns}: {stdout}");
        }
    }
}
