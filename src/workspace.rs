//! Finding the git working trees in a workspace directory.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::scan::Warning;

/// The working trees directly inside `dir`, sorted by name, and warnings
/// for the subdirectories that could not be checked. A working tree is a
/// subdirectory holding a `.git` entry: a directory, or the file a linked
/// worktree or submodule has.
pub fn repositories(dir: &Path) -> Result<(Vec<PathBuf>, Vec<Warning>), Error> {
    if !dir.is_dir() {
        return Err(Error::NotADirectory(dir.to_path_buf()));
    }
    let entries = fs::read_dir(dir).map_err(|source| Error::Unreadable {
        path: dir.to_path_buf(),
        source,
    })?;
    let (mut repositories, mut warnings) = (Vec::new(), Vec::new());
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warnings.push(Warning::unreadable(dir.to_path_buf(), &error));
                continue;
            }
        };
        let path = entry.path();
        // Symbolic links are not followed, as in a scan.
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {}
            Ok(_) => continue,
            Err(error) => {
                warnings.push(Warning::unreadable(path, &error));
                continue;
            }
        }
        match fs::symlink_metadata(path.join(".git")) {
            Ok(_) => repositories.push(path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => warnings.push(Warning::unreadable(path, &error)),
        }
    }
    repositories.sort();
    warnings.sort();
    Ok((repositories, warnings))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn finds_subdirectories_with_a_git_entry_in_name_order() {
        let dir = TempDir::new().unwrap();
        for path in ["b/.git", "a/.git/objects", "plain/src", "nested/inner/.git"] {
            fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        fs::create_dir_all(dir.path().join("linked")).unwrap();
        fs::write(dir.path().join("linked/.git"), "gitdir: ../a/.git\n").unwrap();
        fs::write(dir.path().join("file"), "").unwrap();

        let (repositories, warnings) = repositories(dir.path()).unwrap();
        let names: Vec<_> = repositories
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, ["a", "b", "linked"]);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn fails_on_a_missing_directory() {
        let dir = TempDir::new().unwrap();
        let result = repositories(&dir.path().join("missing"));
        assert!(matches!(result, Err(Error::NotADirectory(_))), "{result:?}");
    }
}
