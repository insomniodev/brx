//! Reading a commit of the repository around a directory: which one a
//! reference names, the files in its tree and their contents.

use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::thread::{self, JoinHandle};

use serde::Serialize;

use super::{
    Problem, classify, command, commit_times, complete, day, git, not_started, probe, revision, run,
};

/// A commit, and what was given to name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reference {
    /// What named the commit, as it was given: a branch, a tag, an id or
    /// any other revision git understands.
    pub name: String,
    /// The full id of the commit.
    pub commit: String,
    /// The UTC day the commit was made, as `YYYY-MM-DD`.
    pub date: String,
}

/// A regular file in a commit's tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeFile {
    /// The file's path from the top of the tree, `/`-separated.
    pub path: String,
    /// The id of the file's contents.
    pub id: String,
}

/// The path of `dir` from the top of the working tree around it,
/// `/`-separated and ending in `/`, or empty for the top itself.
pub fn prefix(dir: &Path) -> Result<String, Problem> {
    let stdout = probe(dir, &["--show-prefix"])?;
    // All past the first line, less the newline that ends it: a name may
    // hold newlines of its own.
    let prefix = stdout.split_once('\n').map_or("", |(_, prefix)| prefix);
    Ok(prefix.strip_suffix('\n').unwrap_or(prefix).to_owned())
}

/// The variable that keeps a git that knows it from fetching what a
/// partial clone does not hold.
const NO_LAZY_FETCH: &str = "GIT_NO_LAZY_FETCH";

/// Run git with `args` on the repository around `dir`, fetching nothing,
/// and return what it printed, or why it could not.
fn local(dir: &Path, args: &[&str]) -> Result<String, Problem> {
    let mut git = command(dir, args);
    git.env(NO_LAZY_FETCH, "1");
    complete(git, args)?.stdout()
}

/// The commit that `name` names in the repository around `dir`, through
/// any tags.
pub fn resolve(dir: &Path, name: &str) -> Result<Reference, Problem> {
    // No revision starts with a dash, and git would read one as an option.
    if name.starts_with('-') {
        return Err(Problem::NoSuchCommit);
    }
    let object = revision(dir, &[], name)?.ok_or(Problem::NoSuchCommit)?;
    // Peeled apart from `name`, which may end in a search, as `:/fix` does.
    let peeled = format!("{object}^{{commit}}");
    let peel = git(dir, &["rev-parse", "--verify", "--quiet", &peeled])?;
    let commit = match peel.code {
        Some(0) => peel.stdout.trim().to_owned(),
        // Git says so on stderr: the object is a tree or a file.
        Some(1) => return Err(Problem::NoSuchCommit),
        _ => return Err(peel.problem()),
    };
    let stdout = run(dir, &["log", "-1", "--format=%ct", &commit, "--"])?;
    let time = commit_times(&stdout)
        .next()
        .ok_or_else(|| Problem::Failed {
            command: String::from("git log"),
            message: String::from("printed no commit time"),
        })?;
    Ok(Reference {
        name: name.to_owned(),
        commit,
        date: day(time),
    })
}

/// Every regular file in the tree of `commit`, an id, in the repository
/// around `dir`, in the tree's order. Symbolic links and submodules are not
/// files of the tree. Nothing is fetched: a partial clone without the
/// commit's directories cannot list them.
pub fn files(dir: &Path, commit: &str) -> Result<Vec<TreeFile>, Problem> {
    let stdout = local(dir, &["ls-tree", "-r", "-z", "--full-tree", commit])?;
    Ok(tree_files(&stdout))
}

/// The regular files among the records `git ls-tree -r -z` prints.
fn tree_files(stdout: &str) -> Vec<TreeFile> {
    // Each record is the mode, the type and the id, a tab and the path,
    // ended by a NUL, which no path holds.
    let records = stdout.split('\0').filter_map(|record| {
        let (entry, path) = record.split_once('\t')?;
        let mut fields = entry.split(' ');
        let (mode, kind, id) = (fields.next()?, fields.next()?, fields.next()?);
        // 100644 and 100755; 120000 is a symbolic link, 160000 a submodule.
        (mode.starts_with("100") && kind == "blob").then(|| TreeFile {
            path: path.to_owned(),
            id: id.to_owned(),
        })
    });
    records.collect()
}

/// The ids of the objects of `commit` that the repository around `dir`
/// does not hold, as a partial clone may not.
fn absent(dir: &Path, commit: &str) -> Result<HashSet<String>, Problem> {
    let list = ["rev-list", "--objects", "--missing=print", "--no-walk"];
    let stdout = local(dir, &[&list[..], &[commit]].concat())?;
    let absent = stdout.lines().filter_map(|line| line.strip_prefix('?'));
    Ok(absent.map(str::to_owned).collect())
}

/// The contents of the files of a commit, read from one `git cat-file
/// --batch` that runs for as long as this does.
pub struct Blobs {
    /// The directory in the repository.
    dir: PathBuf,
    /// The id of the commit.
    commit: String,
    /// The running git.
    batch: Batch,
    /// The objects of the commit that the repository does not hold, known
    /// once git has stopped over one of them.
    absent: Option<HashSet<String>>,
}

impl Blobs {
    /// Start reading the files of `commit`, an id, in the repository around
    /// `dir`, without fetching what a partial clone does not hold.
    pub fn open(dir: &Path, commit: &str) -> Result<Blobs, Problem> {
        Ok(Blobs {
            dir: dir.to_path_buf(),
            commit: commit.to_owned(),
            batch: Batch::start(dir)?,
            absent: None,
        })
    }

    /// Start reading the contents with the id `id`, or `None` when the
    /// repository does not hold them. Whatever of the previous contents was
    /// not read is passed over.
    pub fn read(&mut self, id: &str) -> Result<Option<Blob<'_>>, Problem> {
        let size = self.size(id)?;
        Ok(size.map(|left| Blob {
            batch: &mut self.batch,
            left,
        }))
    }

    /// All of the contents with the id `id`, or `None` when the repository
    /// does not hold them.
    pub fn contents(&mut self, id: &str) -> Result<Option<Vec<u8>>, Problem> {
        let Some(mut blob) = self.read(id)? else {
            return Ok(None);
        };
        let mut contents = Vec::new();
        match blob.read_to_end(&mut contents) {
            Ok(_) => Ok(Some(contents)),
            Err(error) => Err(self.batch.end(&error)),
        }
    }

    /// Ask git for `id` and return the size of what it is about to send,
    /// or `None` when the repository does not hold it.
    fn size(&mut self, id: &str) -> Result<Option<u64>, Problem> {
        if self
            .absent
            .as_ref()
            .is_some_and(|absent| absent.contains(id))
        {
            return Ok(None);
        }
        let error = match self.batch.ask(id) {
            Ok(size) => return Ok(size),
            Err(error) => error,
        };
        let problem = self.batch.end(&error);
        // A git that may not fetch stops at the first object a partial
        // clone lacks, rather than say it is missing: learn which those
        // are, once, and go on without them.
        if self.absent.is_some() {
            return Err(problem);
        }
        match absent(&self.dir, &self.commit) {
            Ok(absent) if absent.contains(id) => self.absent = Some(absent),
            _ => return Err(problem),
        }
        self.batch = Batch::start(&self.dir)?;
        Ok(None)
    }
}

/// One running `git cat-file --batch`.
struct Batch {
    /// The running git.
    child: Child,
    /// Where the ids go, one a line.
    stdin: ChildStdin,
    /// Where each id's size and contents come back.
    stdout: BufReader<ChildStdout>,
    /// What it wrote to stderr, in full once it ends.
    stderr: Option<JoinHandle<String>>,
    /// How much of the last answer is left to read, with the newline that
    /// ends it.
    unread: u64,
}

impl Batch {
    /// The command this runs, to name it in a problem.
    const COMMAND: &str = "git cat-file";

    /// Start a git that reads from the repository around `dir`.
    fn start(dir: &Path) -> Result<Batch, Problem> {
        let spawned = command(dir, &["cat-file", "--batch"])
            .env(NO_LAZY_FETCH, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child =
            spawned.map_err(|error| not_started(String::from(Batch::COMMAND), &error))?;
        let (Some(stdin), Some(stdout), Some(mut stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            unreachable!("all three were piped");
        };
        // Read as it comes, so that git never waits for room to write it.
        let stderr = thread::spawn(move || {
            let mut said = Vec::new();
            let _ = stderr.read_to_end(&mut said);
            String::from_utf8_lossy(&said).into_owned()
        });
        Ok(Batch {
            child,
            stdin,
            stdout: BufReader::with_capacity(64 * 1024, stdout),
            stderr: Some(stderr),
            unread: 0,
        })
    }

    /// Ask git for `id` and return the size of what it is about to send,
    /// or `None` when it says it holds no such object.
    fn ask(&mut self, id: &str) -> io::Result<Option<u64>> {
        let skipped = io::copy(&mut (&mut self.stdout).take(self.unread), &mut io::sink())?;
        if skipped < self.unread {
            return Err(stopped());
        }
        self.unread = 0;
        writeln!(self.stdin, "{id}")?;
        self.stdin.flush()?;
        let mut header = String::new();
        if self.stdout.read_line(&mut header)? == 0 {
            return Err(stopped());
        }
        // `<id> <type> <size>`, or `<id> missing`.
        let header = header.trim_end();
        if header.ends_with(" missing") {
            return Ok(None);
        }
        let size = header.rsplit(' ').next().and_then(|size| size.parse().ok());
        let size: u64 = size.ok_or_else(|| {
            let message = format!("unexpected answer: {header}");
            io::Error::new(io::ErrorKind::InvalidData, message)
        })?;
        self.unread = size + 1;
        Ok(Some(size))
    }

    /// End git, which no longer answers as `error` tells, and say why: by
    /// what it wrote to stderr, or else by `error`.
    fn end(&mut self, error: &io::Error) -> Problem {
        let _ = self.child.kill();
        let code = self.child.wait().ok().and_then(|status| status.code());
        let said = self.stderr.take().and_then(|stderr| stderr.join().ok());
        match said {
            Some(said) if !said.trim().is_empty() => classify(Batch::COMMAND, code, &said),
            _ => Problem::Failed {
                command: String::from(Batch::COMMAND),
                message: error.to_string(),
            },
        }
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        // It may be waiting to write contents nobody will read: it only
        // reads the repository, so ending it loses nothing.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The error for a git that ended before it answered in full.
fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, "git stopped answering")
}

/// The contents of one file, to read from start to end.
pub struct Blob<'b> {
    /// Where the contents come from.
    batch: &'b mut Batch,
    /// How many bytes of the contents are left to read.
    left: u64,
}

impl Read for Blob<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let wanted = usize::try_from(self.left).map_or(buffer.len(), |left| left.min(buffer.len()));
        if wanted == 0 {
            return Ok(0);
        }
        let read = self.batch.stdout.read(&mut buffer[..wanted])?;
        if read == 0 {
            return Err(stopped());
        }
        self.left -= read as u64;
        self.batch.unread -= read as u64;
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixture::{self, commit_all, repository};
    use super::*;

    /// The id of the commit `name` names in `dir`.
    fn id(dir: &Path, name: &str) -> String {
        fixture::git(dir, &["rev-parse", name]).trim().to_owned()
    }

    #[test]
    fn tree_files_are_the_regular_files() {
        let stdout = "100644 blob aaa\ta.rs\0\
                      100755 blob bbb\tbin/run me\0\
                      120000 blob ccc\tlink\0\
                      160000 commit ddd\tsub\0\
                      100644 blob eee\tdir/\tb\n.rs\0";
        let files: Vec<_> = tree_files(stdout)
            .into_iter()
            .map(|file| (file.path, file.id))
            .collect();
        let expected = [
            ("a.rs", "aaa"),
            ("bin/run me", "bbb"),
            ("dir/\tb\n.rs", "eee"),
        ];
        assert_eq!(
            files,
            expected.map(|(path, id)| (path.to_owned(), id.to_owned()))
        );
        assert!(tree_files("").is_empty());
    }

    #[test]
    fn a_reference_resolves_to_its_commit_and_day() {
        let Some(dir) = repository(&[("a.rs", "x\n")]) else {
            return;
        };
        let dir = dir.path();
        assert_eq!(resolve(dir, "HEAD"), Err(Problem::NoSuchCommit));
        commit_all(dir, 1_709_164_800);
        fixture::git(dir, &["tag", "-a", "-m", "one", "v1"]);
        fixture::write(dir, &[("b.rs", "y\n")]);
        commit_all(dir, 1_798_761_600);
        let first = id(dir, "HEAD~1");
        for name in ["v1", "HEAD~1", "HEAD^", &first, &first[..8]] {
            let reference = resolve(dir, name).unwrap();
            assert_eq!(reference.name, name);
            assert_eq!(reference.commit, first, "{name}");
            assert_eq!(reference.date, "2024-02-29", "{name}");
        }
        assert_eq!(resolve(dir, "main").unwrap().date, "2027-01-01");
        // A search for a commit message is a name like any other.
        assert_eq!(resolve(dir, ":/change").unwrap().commit, id(dir, "HEAD"));
        // Nothing by that name, nothing that far back, an option, a tree
        // and a file.
        for name in [
            "nope",
            "HEAD~5",
            "",
            "--all",
            "-1",
            "HEAD^{tree}",
            "HEAD:a.rs",
        ] {
            assert_eq!(resolve(dir, name), Err(Problem::NoSuchCommit), "{name}");
        }
    }

    #[test]
    fn a_directory_has_its_prefix_from_the_top() {
        let Some(dir) = repository(&[("sub/deep/a.rs", "x\n")]) else {
            return;
        };
        assert_eq!(prefix(dir.path()).unwrap(), "");
        assert_eq!(prefix(&dir.path().join("sub/deep")).unwrap(), "sub/deep/");
        assert_eq!(
            prefix(&dir.path().join(".git")),
            Err(Problem::NotARepository)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_prefix_keeps_the_newlines_of_a_name() {
        let Some(dir) = repository(&[("a\nb/c/x.rs", "x\n"), ("a/x.rs", "y\n")]) else {
            return;
        };
        assert_eq!(prefix(&dir.path().join("a\nb")).unwrap(), "a\nb/");
        assert_eq!(prefix(&dir.path().join("a\nb/c")).unwrap(), "a\nb/c/");
    }

    #[test]
    fn files_and_their_contents_come_from_the_commit() {
        let Some(dir) = repository(&[("a.rs", "one\n"), ("sub/b.rs", "two\ntwo\n")]) else {
            return;
        };
        let dir = dir.path();
        commit_all(dir, 0);
        let first = id(dir, "HEAD");
        // Neither a later commit nor the working tree shows in the first.
        fixture::write(dir, &[("a.rs", "changed\n"), ("c.rs", "new\n")]);
        commit_all(dir, 0);
        fixture::write(dir, &[("d.rs", "untracked\n")]);

        // Listed from a subdirectory, the paths still start at the top.
        let listed = files(&dir.join("sub"), &first).unwrap();
        let paths: Vec<_> = listed.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["a.rs", "sub/b.rs"]);

        let mut blobs = Blobs::open(dir, &first).unwrap();
        let mut text = String::new();
        let mut blob = blobs.read(&listed[1].id).unwrap().unwrap();
        // Reading stops at the end of the contents, and stays there.
        blob.read_to_string(&mut text).unwrap();
        assert_eq!(text, "two\ntwo\n");
        assert_eq!(blob.read(&mut [0; 8]).unwrap(), 0);
        // Contents left unread do not leak into the next.
        let mut blob = blobs.read(&listed[1].id).unwrap().unwrap();
        blob.read_exact(&mut [0; 2]).unwrap();
        assert_eq!(blobs.contents(&listed[0].id).unwrap().unwrap(), b"one\n");
        let missing = "0".repeat(first.len());
        assert!(blobs.read(&missing).unwrap().is_none());
        assert_eq!(blobs.contents(&listed[0].id).unwrap().unwrap(), b"one\n");
    }

    #[test]
    fn a_git_that_stops_is_a_problem() {
        let Some(dir) = repository(&[("a.rs", "one\n")]) else {
            return;
        };
        commit_all(dir.path(), 0);
        let file = id(dir.path(), "HEAD:a.rs");
        let mut blobs = Blobs::open(dir.path(), &id(dir.path(), "HEAD")).unwrap();
        blobs.batch.child.kill().unwrap();
        blobs.batch.child.wait().unwrap();
        let problem = blobs.read(&file).map(drop).unwrap_err();
        assert!(
            matches!(&problem, Problem::Failed { command, .. } if command == "git cat-file"),
            "{problem:?}"
        );
    }

    #[test]
    fn outside_a_repository_there_is_no_prefix() {
        let Some(dir) = fixture::outside_any_repository() else {
            return;
        };
        assert_eq!(prefix(dir.path()), Err(Problem::NotARepository));
    }
}
