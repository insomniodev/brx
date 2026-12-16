//! Finding the git working trees in a workspace directory, at any depth,
//! and scanning each.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ignore::{DirEntry, WalkState};

use crate::classify::Attributes;
use crate::scan::{self, Scan, ScanOptions, Warning, WarningKind};
use crate::{Error, analyze};

/// A working tree found in a workspace, and what scanning it found.
#[derive(Debug)]
pub struct Repository {
    /// Its directory, relative to the workspace: empty for the workspace
    /// itself.
    pub path: PathBuf,
    /// Its scan, which leaves out the working trees inside it, or why it
    /// could not be scanned.
    pub scan: Result<Scan, Error>,
}

/// The working trees found in a workspace directory, each scanned on its
/// own.
#[derive(Debug, Default)]
pub struct Workspace {
    /// Each working tree, sorted by path.
    pub repositories: Vec<Repository>,
    /// Problems met looking for working trees outside them, sorted.
    pub warnings: Vec<Warning>,
}

/// Find the working trees in `root`, `root` itself included, at any depth,
/// where a scan with `options` would look, and scan each with `options`. A
/// working tree is a directory holding a `.git` entry: a directory, or the
/// file a linked worktree or submodule has. Each one's scan leaves out the
/// working trees inside it, which are found and scanned in turn, so that
/// each file counts once. One that the scan of the directory around it
/// would call vendored is a dependency, and is not scanned. Fails when
/// `root` is not a readable directory or a glob does not parse.
pub fn scan(root: &Path, options: &ScanOptions) -> Result<Workspace, Error> {
    crate::check_root(root)?;
    scan::check_globs(options)?;
    let (mut pending, mut warnings) = if matches!(has_git(root), Ok(true)) {
        // Its scan finds the working trees inside it.
        (vec![PathBuf::new()], Vec::new())
    } else {
        search(root, options)?
    };
    let options = ScanOptions {
        skip_repositories: true,
        ..options.clone()
    };
    let mut repositories = Vec::new();
    while let Some(path) = pending.pop() {
        let scan = analyze(&within(root, &path), &options);
        if let Ok(scan) = &scan {
            pending.extend(scan.repositories.iter().map(|inner| path.join(inner)));
        }
        repositories.push(Repository { path, scan });
    }
    repositories.sort_by(|a, b| a.path.cmp(&b.path));
    warnings.sort();
    Ok(Workspace {
        repositories,
        warnings,
    })
}

/// The directory `relative` to `root`, which is `root` itself when
/// `relative` is empty.
pub(crate) fn within(root: &Path, relative: &Path) -> PathBuf {
    if relative.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(relative)
    }
}

/// What the search for working trees found, from every walker thread.
#[derive(Default)]
struct Found {
    /// The working trees, relative to the root, in any order.
    repositories: Vec<PathBuf>,
    /// Problems met, in any order.
    warnings: Vec<Warning>,
}

/// Walk `root` as a scan with `options` would, without entering the
/// working trees it finds, and return those that are not vendored, with
/// the problems met.
fn search(root: &Path, options: &ScanOptions) -> Result<(Vec<PathBuf>, Vec<Warning>), Error> {
    let walker = scan::walker(root, options)?;
    let attributes = Attributes::new(root);
    let found = Mutex::new(Found::default());
    walker.build_parallel().run(|| {
        let (attributes, found) = (&attributes, &found);
        Box::new(move |entry| visit(root, attributes, entry, found))
    });
    let mut found = found.into_inner().expect("a walker thread panicked");
    for (path, reason) in attributes.into_problems() {
        let mut warning = Warning::unreadable(path, &reason);
        warning.kind = WarningKind::Attributes;
        found.warnings.push(warning);
    }
    Ok((found.repositories, found.warnings))
}

/// Note what one entry of the search under `root`, whose `.gitattributes`
/// are `attributes`, shows in `found`, and tell the walk whether to enter
/// it.
fn visit(
    root: &Path,
    attributes: &Attributes,
    entry: Result<DirEntry, ignore::Error>,
    found: &Mutex<Found>,
) -> WalkState {
    // Working trees and problems are rare: taking the lock for each costs
    // little.
    let lock = || found.lock().expect("a walker thread panicked");
    let entry = match entry {
        Ok(entry) => entry,
        Err(error) => {
            Warning::from_walk(error, &mut lock().warnings);
            return WalkState::Continue;
        }
    };
    if !entry.file_type().is_some_and(|t| t.is_dir()) {
        return WalkState::Continue;
    }
    if entry.depth() > 0 {
        let path = entry.path();
        match has_git(path) {
            Ok(true) => {
                // Its own scan reports the problems of what is in it.
                let relative = path.strip_prefix(root).unwrap_or(path);
                if !scan::is_vendored(relative, &attributes.lookup(path)) {
                    lock().repositories.push(relative.to_path_buf());
                }
                return WalkState::Skip;
            }
            Ok(false) => {}
            Err(error) => {
                let warning = Warning::unreadable(path.to_path_buf(), &error);
                lock().warnings.push(warning);
                return WalkState::Skip;
            }
        }
    }
    // An ignore file of this directory that could not be parsed.
    if let Some(error) = entry.error() {
        Warning::from_walk(error.clone(), &mut lock().warnings);
    }
    WalkState::Continue
}

/// Whether the directory `dir` holds a `.git` entry, or why that cannot be
/// told.
fn has_git(dir: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(dir.join(".git")) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    /// A directory holding `files` (path, contents).
    fn workspace(files: &[(&str, &str)]) -> TempDir {
        let dir = TempDir::new().unwrap();
        for (path, contents) in files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        dir
    }

    /// The paths of the working trees in `dir`, `/`-separated, with the
    /// lines each one counts, scanned with `options`.
    fn found(dir: &Path, options: &ScanOptions) -> Vec<(String, u64)> {
        let workspace = scan(dir, options).unwrap();
        assert!(workspace.warnings.is_empty(), "{:?}", workspace.warnings);
        let lines = |scan: &Scan| scan.counts.iter().map(|c| c.stats.lines).sum();
        workspace
            .repositories
            .iter()
            .map(|repository| {
                let scan = repository.scan.as_ref().unwrap();
                (scan::slash(&repository.path), lines(scan))
            })
            .collect()
    }

    #[test]
    fn finds_working_trees_at_any_depth_in_path_order() {
        let dir = workspace(&[
            ("b/.git/HEAD", ""),
            ("b/main.rs", "fn main() {}\n"),
            ("a/.git/objects/x.rs", "fn x() {}\n"),
            ("a/lib.rs", "fn a() {}\nfn b() {}\n"),
            ("group/deep/c/.git/HEAD", ""),
            ("group/deep/c/c.rs", "fn c() {}\n"),
            ("group/notes.rs", "fn n() {}\n"),
            ("linked/.git", "gitdir: ../a/.git\n"),
            ("linked/app.rs", "fn l() {}\n"),
            ("plain/src/p.rs", "fn p() {}\n"),
            ("file.rs", "fn f() {}\n"),
        ]);
        let found = found(dir.path(), &ScanOptions::default());
        let expected = [("a", 2), ("b", 1), ("group/deep/c", 1), ("linked", 1)];
        let expected: Vec<_> = expected
            .iter()
            .map(|(p, n)| ((*p).to_owned(), *n))
            .collect();
        assert_eq!(found, expected);
    }

    #[test]
    fn a_working_tree_inside_another_counts_on_its_own() {
        let dir = workspace(&[
            ("outer/.git/HEAD", ""),
            ("outer/main.rs", "fn main() {}\n"),
            (
                "outer/libs/inner/.git",
                "gitdir: ../../.git/modules/inner\n",
            ),
            ("outer/libs/inner/lib.rs", "fn a() {}\nfn b() {}\n"),
            ("outer/libs/inner/deeper/.git/HEAD", ""),
            (
                "outer/libs/inner/deeper/d.rs",
                "fn d() {}\nfn e() {}\nfn f() {}\n",
            ),
            (
                "outer/libs/shared.rs",
                "fn s() {}\nfn t() {}\nfn u() {}\nfn v() {}\n",
            ),
        ]);
        let found = found(dir.path(), &ScanOptions::default());
        let expected = [
            ("outer", 5),
            ("outer/libs/inner", 2),
            ("outer/libs/inner/deeper", 3),
        ];
        let expected: Vec<_> = expected
            .iter()
            .map(|(p, n)| ((*p).to_owned(), *n))
            .collect();
        assert_eq!(found, expected);
    }

    #[test]
    fn a_working_tree_in_a_vendored_directory_is_a_dependency() {
        let dir = workspace(&[
            ("app/.git/HEAD", ""),
            ("app/main.rs", "fn main() {}\n"),
            (
                "app/third_party/dep/.git",
                "gitdir: ../../.git/modules/dep\n",
            ),
            ("app/third_party/dep/dep.rs", "fn d() {}\n"),
            ("app/vendor/.git/HEAD", ""),
            ("node_modules/pkg/.git/HEAD", ""),
            ("node_modules/pkg/index.js", "x;\n"),
            ("vendor/.git/HEAD", ""),
            ("vendor/v.rs", "fn v() {}\n"),
        ]);
        let found = found(dir.path(), &ScanOptions::default());
        let paths: Vec<_> = found.iter().map(|(path, _)| path.as_str()).collect();
        // A working tree named like a vendored directory is not in one.
        assert_eq!(paths, ["app", "app/vendor", "vendor"]);
        assert_eq!(found[0].1, 1, "{found:?}");
    }

    #[test]
    fn the_workspace_may_be_a_working_tree_itself() {
        let dir = workspace(&[
            (".git/HEAD", ""),
            ("main.rs", "fn main() {}\n"),
            ("sub/.git", "gitdir: ../.git/modules/sub\n"),
            ("sub/lib.rs", "fn a() {}\nfn b() {}\n"),
        ]);
        let found = found(dir.path(), &ScanOptions::default());
        let expected = [(String::new(), 1), (String::from("sub"), 2)];
        assert_eq!(found, expected);
    }

    #[test]
    fn gitattributes_decide_which_working_trees_are_dependencies() {
        let dir = workspace(&[
            (".gitattributes", "deps/** linguist-vendored\n"),
            ("deps/x/.git/HEAD", ""),
            ("app/.git/HEAD", ""),
            (
                "app/.gitattributes",
                "third_party/** -linguist-vendored\nlibs/** linguist-vendored\n",
            ),
            ("app/third_party/kept/.git/HEAD", ""),
            ("app/third_party/kept/k.rs", "fn k() {}\n"),
            ("app/libs/dep/.git/HEAD", ""),
        ]);
        let found = found(dir.path(), &ScanOptions::default());
        let paths: Vec<_> = found.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(paths, ["app", "app/third_party/kept"]);
    }

    #[test]
    fn working_trees_are_found_where_a_scan_would_look() {
        let dir = workspace(&[
            (".gitignore", "ignored/\n"),
            ("ignored/a/.git/HEAD", ""),
            (".hidden/b/.git/HEAD", ""),
            ("old/c/.git/HEAD", ""),
            ("d/.git/HEAD", ""),
            ("d/.gitignore", "skipped/\n"),
            ("d/skipped/e/.git/HEAD", ""),
            ("d/.worktrees/f/.git", "gitdir: ../../.git/worktrees/f\n"),
        ]);
        let paths = |options: &ScanOptions| {
            let found = found(dir.path(), options);
            found.into_iter().map(|(path, _)| path).collect::<Vec<_>>()
        };
        assert_eq!(paths(&ScanOptions::default()), ["d", "old/c"]);
        let hidden = ScanOptions {
            hidden: true,
            ..ScanOptions::default()
        };
        assert_eq!(
            paths(&hidden),
            [".hidden/b", "d", "d/.worktrees/f", "old/c"]
        );
        let no_ignore = ScanOptions {
            no_ignore: true,
            ..ScanOptions::default()
        };
        assert_eq!(
            paths(&no_ignore),
            ["d", "d/skipped/e", "ignored/a", "old/c"]
        );
        let excluded = ScanOptions {
            exclude: vec![String::from("old")],
            ..ScanOptions::default()
        };
        assert_eq!(paths(&excluded), ["d"]);
    }

    #[test]
    fn fails_on_a_missing_directory() {
        let dir = TempDir::new().unwrap();
        let result = scan(&dir.path().join("missing"), &ScanOptions::default());
        assert!(matches!(result, Err(Error::NotADirectory(_))), "{result:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_that_cannot_be_searched_is_a_warning() {
        use std::os::unix::fs::PermissionsExt;

        let dir = workspace(&[("ok/.git/HEAD", ""), ("locked/x/.git/HEAD", "")]);
        let locked = dir.path().join("locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let readable = fs::read_dir(&locked).is_ok();
        let workspace = scan(dir.path(), &ScanOptions::default());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        if readable {
            eprintln!("skipped: this user can read files regardless of their mode");
            return;
        }
        let workspace = workspace.unwrap();
        let paths: Vec<_> = workspace.repositories.iter().map(|r| &r.path).collect();
        assert_eq!(paths, [Path::new("ok")]);
        assert_eq!(workspace.warnings.len(), 1, "{:?}", workspace.warnings);
        assert_eq!(workspace.warnings[0].path.as_deref(), Some(&*locked));
        assert_eq!(workspace.warnings[0].kind, WarningKind::Unreadable);
    }
}
