//! Scanning what a directory held at a commit as [`crate::scan`] scans what
//! it holds now: the same choice of files, by the commit's own ignore
//! rules, and the same classification and measurement, by its own
//! `.gitattributes`.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::overrides::Override;

use crate::Error;
use crate::classify::{self, Attributes, Given};
use crate::git::{self, Blobs, Problem, Reference};
use crate::scan::{self, Measured, Scan, ScanOptions, Tally, Warning, WarningKind};

/// The ignore file that is not git's.
const IGNORE: &str = ".ignore";

/// Git's ignore file.
const GITIGNORE: &str = ".gitignore";

/// Scan what the directory `root` held at the commit `reference` names, as
/// `options` say, reading the commit from the repository around `root` and
/// nothing from the working tree. With `keep_files`, also return each
/// counted file, sorted by path, with a hash of its contents.
pub fn scan(
    root: &Path,
    reference: &Reference,
    options: &ScanOptions,
    keep_files: bool,
) -> Result<(Scan, Vec<Measured>), Error> {
    let overrides = scan::overrides(root, options)?;
    read(root, reference, options, overrides, keep_files).map_err(|problem| Error::Compare {
        reference: reference.name.clone(),
        problem,
    })
}

/// Scan as [`scan()`] does, with the `overrides` that `options` ask for.
fn read(
    root: &Path,
    reference: &Reference,
    options: &ScanOptions,
    overrides: Override,
    keep_files: bool,
) -> Result<(Scan, Vec<Measured>), Problem> {
    let prefix = git::prefix(root)?;
    let files = git::files(root, &reference.commit)?;
    let mut blobs = Blobs::open(root, &reference.commit)?;
    let mut tally = Tally::default();
    // The root's directory from the top of the tree: empty for the top.
    let root_dir = prefix.trim_end_matches('/');
    let named = Named {
        reference: &reference.name,
    };

    let mut rules = Rules::default();
    for file in &files {
        let (dir, name) = split(&file.path);
        if ![IGNORE, GITIGNORE, classify::FILE_NAME].contains(&name) {
            continue;
        }
        let below = below(dir, root_dir);
        // Rules reach down only: those beside the root's path do not apply.
        if below.is_none() && !is_above(dir, root_dir) {
            continue;
        }
        let Some(text) = blobs.contents(&file.id)? else {
            tally.warnings.push(named.missing(&file.path));
            continue;
        };
        let text = String::from_utf8_lossy(&text).into_owned();
        if name != classify::FILE_NAME {
            if !options.no_ignore {
                rules.ignores.insert(file.path.clone(), text);
            }
            continue;
        }
        let given = Given {
            name: named.path(&file.path),
            text,
        };
        match below {
            Some(below) => drop(rules.attributes_below.insert(path(below), given)),
            None => {
                let from_dir = root_dir[dir.len()..].trim_start_matches('/');
                rules.attributes_above.push((path(from_dir), given));
            }
        }
    }
    // The tree lists a directory's files before those of the ones below it
    // only by name: order the ancestors outermost first.
    rules
        .attributes_above
        .sort_by_key(|(from_dir, _)| std::cmp::Reverse(from_dir.as_os_str().len()));
    let attributes = Attributes::given(rules.attributes_above, rules.attributes_below);
    let mut chooser = Chooser::new(root, root_dir, options, overrides, rules.ignores);

    for file in &files {
        let Some(relative) = below(split(&file.path).0, root_dir) else {
            continue;
        };
        let relative = match relative {
            "" => split(&file.path).1.to_owned(),
            dir => format!("{dir}/{}", split(&file.path).1),
        };
        if !chooser.chooses(&relative, &named, &mut tally.warnings) {
            continue;
        }
        let relative = path(&relative);
        let overrides = attributes.lookup_relative(&relative);
        // A git that stops is a problem for the whole scan, not for a file.
        let mut stopped = None;
        let (source, stop) = (&mut blobs, &mut stopped);
        let measured = scan::measure(&relative, &overrides, keep_files, move || {
            match source.read(&file.id) {
                Ok(Some(blob)) => Ok(blob),
                Ok(None) => Err(io::Error::new(io::ErrorKind::NotFound, MISSING)),
                Err(problem) => {
                    let error = io::Error::other(problem.to_string());
                    *stop = Some(problem);
                    Err(error)
                }
            }
        });
        if let Some(problem) = stopped {
            return Err(problem);
        }
        match measured {
            Ok(outcome) => tally.count(&relative, outcome, options.depth, keep_files),
            Err(error) => tally.warnings.push(named.unreadable(&file.path, &error)),
        }
    }
    for (file, reason) in attributes.into_problems() {
        let mut warning = Warning::unreadable(file, &reason);
        warning.kind = WarningKind::Attributes;
        tally.warnings.push(warning);
    }
    Ok(tally.into_parts())
}

/// Why contents the tree names cannot be read: a partial or damaged clone.
const MISSING: &str = "not in the repository";

/// How the files of a commit are named in warnings: as git names them,
/// `REFERENCE:path/from/the/top`.
struct Named<'a> {
    /// What named the commit.
    reference: &'a str,
}

impl Named<'_> {
    /// The name of the file at `path` from the top of the tree.
    fn path(&self, path: &str) -> PathBuf {
        PathBuf::from(format!("{}:{path}", self.reference))
    }

    /// A warning that the file at `path` could not be read, for `reason`.
    fn unreadable(&self, path: &str, reason: &dyn std::fmt::Display) -> Warning {
        Warning::unreadable(self.path(path), reason)
    }

    /// A warning that the repository does not hold the file at `path`.
    fn missing(&self, path: &str) -> Warning {
        self.unreadable(path, &MISSING)
    }

    /// A warning that `reason` keeps a rule of the ignore file at `path`
    /// from being used.
    fn ignore_rule(&self, path: &str, reason: &dyn std::fmt::Display) -> Warning {
        let mut warning = self.unreadable(path, reason);
        warning.kind = WarningKind::IgnoreRule;
        warning
    }
}

/// The rule files of a commit that apply under the root.
#[derive(Default)]
struct Rules {
    /// The contents of the ignore files, by path from the top of the tree.
    ignores: HashMap<String, String>,
    /// The `.gitattributes` above the root, each with the root's path from
    /// its directory.
    attributes_above: Vec<(PathBuf, Given)>,
    /// The `.gitattributes` of the root and below, by directory from the
    /// root.
    attributes_below: HashMap<PathBuf, Given>,
}

/// The directory and the name of the file at `path`, `/`-separated: the
/// directory is empty for a file at the top.
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// The directory `dir` as seen from the directory `root_dir`, both from the
/// top of the tree, when it is `root_dir` or below it: empty for `root_dir`
/// itself.
fn below<'d>(dir: &'d str, root_dir: &str) -> Option<&'d str> {
    if root_dir.is_empty() {
        return Some(dir);
    }
    let rest = dir.strip_prefix(root_dir)?;
    match rest.strip_prefix('/') {
        Some(below) => Some(below),
        None if rest.is_empty() => Some(""),
        // Another directory whose name starts as the root's does.
        None => None,
    }
}

/// Whether the directory `dir` is above the directory `root_dir`, both from
/// the top of the tree.
fn is_above(dir: &str, root_dir: &str) -> bool {
    dir != root_dir && below(root_dir, dir).is_some()
}

/// A `/`-separated path as the platform writes it.
fn path(slashed: &str) -> PathBuf {
    slashed.split('/').collect()
}

/// What a set of ignore rules says of a path.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// No rule matches.
    Nothing,
    /// A rule ignores it.
    Ignore,
    /// A negated rule keeps it, against what ranks lower.
    Keep,
}

impl Verdict {
    /// What a match from the walker's own matchers amounts to.
    fn of<T>(matched: Match<T>) -> Verdict {
        match matched {
            Match::None => Verdict::Nothing,
            Match::Ignore(_) => Verdict::Ignore,
            Match::Whitelist(_) => Verdict::Keep,
        }
    }

    /// This verdict, or the one `other` gives when this is none.
    fn or(self, other: impl FnOnce() -> Verdict) -> Verdict {
        match self {
            Verdict::Nothing => other(),
            verdict => verdict,
        }
    }
}

/// The ignore rules of one directory.
#[derive(Default)]
struct Ignores {
    /// Its `.ignore` file.
    ignore: Option<Gitignore>,
    /// Its `.gitignore` file.
    gitignore: Option<Gitignore>,
}

/// The rules that a directory at or above the top of the working tree holds
/// on the disk.
struct Above {
    /// Its ignore files, or none for the top, whose own are the commit's.
    files: Ignores,
    /// The exclude file of the repository it is the top of, if it is one.
    exclude: Option<Gitignore>,
    /// The path of the top of the tree from it.
    top: PathBuf,
}

/// Decides which files of a commit a scan visits, as the walker decides for
/// a directory: by the `--include` and `--exclude` globs, then the ignore
/// files, then whether the file is hidden. A file in a directory the
/// walker would not enter is not visited either.
struct Chooser<'a> {
    /// The directory being scanned, as the walker would be given it.
    root: &'a Path,
    /// The root's directory from the top of the tree, empty for the top.
    root_dir: &'a str,
    /// What to visit.
    options: &'a ScanOptions,
    /// The `--include` and `--exclude` globs.
    overrides: Override,
    /// The contents of the commit's ignore files, by path from the top.
    texts: HashMap<String, String>,
    /// The rules of each directory asked about so far, by path from the top.
    parsed: HashMap<String, Rc<Ignores>>,
    /// The rules on the disk of the top of the tree and of each directory
    /// above it, nearest first.
    above: Vec<Above>,
    /// The user's global ignore file.
    global: Gitignore,
    /// Whether the walker would enter each directory asked about so far, by
    /// path from the root.
    entered: HashMap<String, bool>,
}

impl<'a> Chooser<'a> {
    /// Prepare to choose among the files below `root`, which is `root_dir`
    /// in the tree, given the `texts` of the commit's ignore files. The
    /// rules that no commit holds are read as they are now: the exclude
    /// file of the repository, the ignore and exclude files above it, and
    /// the user's global ignore file.
    fn new(
        root: &'a Path,
        root_dir: &'a str,
        options: &'a ScanOptions,
        overrides: Override,
        texts: HashMap<String, String>,
    ) -> Chooser<'a> {
        let (mut above, mut global) = (Vec::new(), Gitignore::empty());
        if !options.no_ignore {
            // The scan of the directory reports what is wrong with these.
            above = rules_above(root, root_dir);
            global = Gitignore::global().0;
        }
        Chooser {
            root,
            root_dir,
            options,
            overrides,
            texts,
            parsed: HashMap::new(),
            above,
            global,
            entered: HashMap::new(),
        }
    }

    /// Whether the scan visits the file `relative` to the root, adding to
    /// `warnings` what is wrong with the ignore files it first reads.
    fn chooses(&mut self, relative: &str, named: &Named, warnings: &mut Vec<Warning>) -> bool {
        self.enters(split(relative).0, named, warnings)
            && !self.skips(relative, false, named, warnings)
    }

    /// Whether the walker would enter the directory `dir`, relative to the
    /// root: neither it nor a directory above it is skipped.
    fn enters(&mut self, dir: &str, named: &Named, warnings: &mut Vec<Warning>) -> bool {
        if dir.is_empty() {
            return true;
        }
        if let Some(&entered) = self.entered.get(dir) {
            return entered;
        }
        let entered =
            self.enters(split(dir).0, named, warnings) && !self.skips(dir, true, named, warnings);
        self.entered.insert(dir.to_owned(), entered);
        entered
    }

    /// Whether the walker would skip the entry `relative` to the root, a
    /// directory or a file, in a directory it enters.
    fn skips(
        &mut self,
        relative: &str,
        is_dir: bool,
        named: &Named,
        warnings: &mut Vec<Warning>,
    ) -> bool {
        // The globs rank first, and what they keep is kept though hidden.
        match Verdict::of(
            self.overrides
                .matched(self.root.join(path(relative)), is_dir),
        ) {
            Verdict::Ignore => return true,
            Verdict::Keep => return false,
            Verdict::Nothing => {}
        }
        if !self.options.no_ignore {
            match self.ignored(relative, is_dir, named, warnings) {
                Verdict::Ignore => return true,
                Verdict::Keep => return false,
                Verdict::Nothing => {}
            }
        }
        !self.options.hidden && split(relative).1.starts_with('.')
    }

    /// What the ignore rules say of the entry `relative` to the root: the
    /// nearest `.ignore` that matches, else the nearest `.gitignore`, else
    /// the nearest exclude file, else the global ignore file.
    fn ignored(
        &mut self,
        relative: &str,
        is_dir: bool,
        named: &Named,
        warnings: &mut Vec<Warning>,
    ) -> Verdict {
        let from_top = match self.root_dir {
            "" => relative.to_owned(),
            root_dir => format!("{root_dir}/{relative}"),
        };
        let (mut ignore, mut gitignore) = (Verdict::Nothing, Verdict::Nothing);
        // Each directory from the entry's own up to the top of the tree,
        // with the entry's path from it.
        let mut dir = split(&from_top).0;
        loop {
            let rules = self.rules(dir, named, warnings);
            let from_dir = path(from_top[dir.len()..].trim_start_matches('/'));
            let said = |rules: &Option<Gitignore>| match rules {
                Some(rules) => Verdict::of(rules.matched(&from_dir, is_dir)),
                None => Verdict::Nothing,
            };
            ignore = ignore.or(|| said(&rules.ignore));
            gitignore = gitignore.or(|| said(&rules.gitignore));
            if dir.is_empty() {
                break;
            }
            dir = split(dir).0;
        }
        let from_top = path(&from_top);
        let mut exclude = Verdict::Nothing;
        for level in &self.above {
            let from_level = level.top.join(&from_top);
            let said = |rules: &Option<Gitignore>| match rules {
                Some(rules) => Verdict::of(rules.matched(&from_level, is_dir)),
                None => Verdict::Nothing,
            };
            ignore = ignore.or(|| said(&level.files.ignore));
            gitignore = gitignore.or(|| said(&level.files.gitignore));
            exclude = exclude.or(|| said(&level.exclude));
        }
        ignore.or(|| gitignore).or(|| exclude).or(|| {
            let walked = self.root.join(path(relative));
            Verdict::of(self.global.matched(walked, is_dir))
        })
    }

    /// The rules of the directory `dir`, from the top of the tree, parsed
    /// when first asked for.
    fn rules(&mut self, dir: &str, named: &Named, warnings: &mut Vec<Warning>) -> Rc<Ignores> {
        if let Some(rules) = self.parsed.get(dir) {
            return Rc::clone(rules);
        }
        let mut load = |name: &str| {
            let file = match dir {
                "" => name.to_owned(),
                dir => format!("{dir}/{name}"),
            };
            let text = self.texts.get(&file)?;
            Some(parse(text, |reason| {
                warnings.push(named.ignore_rule(&file, reason));
            }))
        };
        let rules = Rc::new(Ignores {
            ignore: load(IGNORE),
            gitignore: load(GITIGNORE),
        });
        self.parsed.insert(dir.to_owned(), Rc::clone(&rules));
        rules
    }
}

/// The rules in `text`, the contents of an ignore file, whose patterns
/// match paths from the file's directory. Each rule that cannot be used is
/// reported to `problem`, and the others still apply.
fn parse(text: &str, mut problem: impl FnMut(&dyn std::fmt::Display)) -> Gitignore {
    // The root "." keeps `matched` from stripping a leading part of the
    // relative paths it is given.
    let mut builder = GitignoreBuilder::new(".");
    for (index, line) in text.lines().enumerate() {
        // As git does, pass over a byte-order mark.
        let line = match index {
            0 => line.trim_start_matches('\u{feff}'),
            _ => line,
        };
        if let Err(error) = builder.add_line(None, line) {
            problem(&format_args!("line {}: {error}", index + 1));
        }
    }
    builder.build().unwrap_or_else(|error| {
        problem(&error);
        Gitignore::empty()
    })
}

/// The rules in the ignore file at `file` on the disk, whose patterns match
/// paths from the file's directory; what cannot be used is left out.
fn from_file(file: &Path) -> Gitignore {
    let mut builder = GitignoreBuilder::new(".");
    // What it returns is a problem with some line: the others are added.
    let _ = builder.add(file);
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

/// The rules on the disk of the top of the working tree and of each
/// directory above it, nearest first: the walker reads them all, whatever
/// repository they belong to. `root` is the directory `root_dir` from the
/// top.
fn rules_above(root: &Path, root_dir: &str) -> Vec<Above> {
    let Ok(root) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let levels = root_dir.split('/').filter(|name| !name.is_empty()).count();
    let Some(top) = root.ancestors().nth(levels) else {
        return Vec::new();
    };
    let above = top.ancestors().filter_map(|dir| {
        let from_dir = top.strip_prefix(dir).ok()?;
        let held = |file: PathBuf| file.is_file().then(|| from_file(&file));
        // The top's own ignore files are those of the commit.
        let own = |name: &str| (dir != top).then(|| dir.join(name)).and_then(held);
        Some(Above {
            files: Ignores {
                ignore: own(IGNORE),
                gitignore: own(GITIGNORE),
            },
            exclude: exclude_file(dir).and_then(held),
            top: from_dir.to_path_buf(),
        })
    });
    above.collect()
}

/// Where the walker looks for the exclude file of a repository whose
/// working tree is `dir`: in its `.git` directory, or for a linked worktree
/// in the repository it is linked to. It finds none behind any other `.git`
/// file, such as a submodule's.
fn exclude_file(dir: &Path) -> Option<PathBuf> {
    const EXCLUDE: &str = "info/exclude";
    let git = dir.join(".git");
    if !fs::metadata(&git).is_ok_and(|metadata| metadata.is_file()) {
        return Some(git.join(EXCLUDE));
    }
    let first_line = |file: &Path| {
        let text = fs::read_to_string(file).ok()?;
        text.lines().next().map(str::to_owned)
    };
    let git_dir = PathBuf::from(first_line(&git)?.strip_prefix("gitdir: ")?);
    let common = first_line(&git_dir.join("commondir"))?;
    let common = match common.starts_with('.') {
        true => git_dir.join(common),
        false => PathBuf::from(common),
    };
    Some(common.join(EXCLUDE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::fixture::{self, commit_all, repository};

    #[test]
    fn directories_are_told_from_the_root() {
        assert_eq!(below("a/b", ""), Some("a/b"));
        assert_eq!(below("", ""), Some(""));
        assert_eq!(below("a/b", "a/b"), Some(""));
        assert_eq!(below("a/b/c/d", "a/b"), Some("c/d"));
        assert_eq!(below("a/bc", "a/b"), None);
        assert_eq!(below("a", "a/b"), None);
        assert_eq!(below("", "a/b"), None);
        assert!(is_above("", "a/b"));
        assert!(is_above("a", "a/b"));
        assert!(!is_above("a/b", "a/b"));
        assert!(!is_above("a/b/c", "a/b"));
        assert!(!is_above("x", "a/b"));
        assert!(!is_above("", ""));
        assert_eq!(split("a/b/c.rs"), ("a/b", "c.rs"));
        assert_eq!(split("c.rs"), ("", "c.rs"));
    }

    /// The commit HEAD names in `dir`.
    fn head(dir: &Path) -> Reference {
        git::resolve(dir, "HEAD").unwrap()
    }

    /// What a scan counted, by group and language.
    type Counts = Vec<(String, &'static str, bool, scan::Stats)>;

    /// What a scan counted, could not recognize and skipped, to compare.
    fn found(scan: &Scan) -> (Counts, u64, scan::Skipped) {
        let counts: Vec<_> = scan
            .counts
            .iter()
            .map(|c| (c.group.clone(), c.language.name, c.code, c.stats))
            .collect();
        (counts, scan.unrecognized, scan.skipped)
    }

    /// What was counted, as (path, language, lines).
    fn listed(files: &[Measured]) -> Vec<(&str, &str, u64)> {
        files
            .iter()
            .map(|file| (file.path.as_str(), file.language.name, file.stats.lines))
            .collect()
    }

    /// A repository whose files meet every rule that chooses or classifies
    /// them, all committed.
    fn committed() -> Option<tempfile::TempDir> {
        let dir = repository(&[
            ("main.rs", "fn main() {}\n"),
            ("README.md", "# x\n\ntext\n"),
            ("notes.txt", "kept by .ignore\n"),
            ("debug.log", "ignored\n"),
            ("keep.log", "kept\n"),
            ("local.py", "excluded by the repository\n"),
            (".hidden.rs", "fn hidden() {}\n"),
            (".config/tool.py", "x = 1\n"),
            ("build/out.rs", "fn out() {}\n"),
            ("build/keep/in.rs", "fn kept() {}\n"),
            ("src/lib.rs", "pub fn a() {}\npub fn b() {}\n"),
            ("src/gen.rs", "// @generated\nfn g() {}\n"),
            ("src/data.bin.rs", "fn x() {}\0\n"),
            ("src/deep/er/mod.rs", "mod x;\n"),
            ("src/deep/er/skip.rs", "mod y;\n"),
            ("src/deep/.gitignore", "skip.rs\n/er/unanchored\n"),
            ("src/tmp/a.rs", "fn tmp() {}\n"),
            ("web/app.ts", "let a = 1;\nlet b = 2;\nlet c = 3;\n"),
            ("web/style.css", "a {}\n"),
            ("web/node_modules/x/index.js", "x\n"),
            ("web/dist/app.js", "built\n"),
            ("web/.ignore", "dist/\n!*.log\n"),
            ("web/trace.log", "kept by a nearer .ignore\n"),
            ("docs/guide.md", "guide\n"),
            ("docs/api.rs", "fn doc() {}\n"),
            ("vendor/lib.c", "int x;\n"),
            ("odd/file.xyz", "?\n"),
            ("odd/run", "#!/usr/bin/env python3\nprint(1)\n"),
            (
                ".gitignore",
                "*.log\n!keep.log\n/build/*\n!/build/keep/\ntmp/\nnotes.txt\n",
            ),
            (".ignore", "!notes.txt\n"),
            (
                ".gitattributes",
                "docs/** linguist-documentation\n*.txt linguist-detectable\n",
            ),
            ("web/.gitattributes", "*.css linguist-language=SCSS\n"),
        ])?;
        fixture::write(dir.path(), &[(".git/info/exclude", "local.py\n")]);
        // Ignored files are committed all the same: the scan skips them by
        // the rules, tracked or not.
        fixture::git(dir.path(), &["add", "--all", "--force"]);
        commit_all(dir.path(), 0);
        Some(dir)
    }

    #[test]
    fn a_commit_scans_as_its_checkout_does() {
        let Some(dir) = committed() else {
            return;
        };
        let options = |change: &dyn Fn(&mut ScanOptions)| {
            let mut options = ScanOptions {
                skip_repositories: true,
                ..ScanOptions::default()
            };
            change(&mut options);
            options
        };
        let globs = |globs: &[&str]| globs.iter().map(|g| (*g).to_owned()).collect::<Vec<_>>();
        let every = [
            options(&|_| {}),
            options(&|o| o.hidden = true),
            options(&|o| o.no_ignore = true),
            options(&|o| (o.hidden, o.no_ignore) = (true, true)),
            options(&|o| o.depth = Some(2)),
            options(&|o| o.include = globs(&["*.rs"])),
            options(&|o| o.include = globs(&["*.log", "src/**"])),
            options(&|o| o.exclude = globs(&["src", "*.ts"])),
            options(&|o| (o.include, o.exclude) = (globs(&["*.rs", "web/**"]), globs(&["deep"]))),
            options(&|o| o.include = globs(&[".config/**", "build"])),
        ];
        for root in ["", "src", "src/deep", "web", "build"] {
            let root = dir.path().join(root);
            for options in &every {
                let (now, now_files) = scan::walk(&root, options, true).unwrap();
                let (then, then_files) = scan(&root, &head(&root), options, true).unwrap();
                let context = format!("{} with {options:?}", root.display());
                assert_eq!(found(&then), found(&now), "{context}");
                assert_eq!(listed(&then_files), listed(&now_files), "{context}");
                let hashes = |files: &[Measured]| files.iter().map(|f| f.hash).collect::<Vec<_>>();
                assert_eq!(hashes(&then_files), hashes(&now_files), "{context}");
                assert!(then.warnings.is_empty(), "{:?}", then.warnings);
            }
        }
    }

    #[test]
    fn the_fixture_meets_every_rule() {
        let Some(dir) = committed() else {
            return;
        };
        let options = ScanOptions::default();
        let (scan, files) = scan(dir.path(), &head(dir.path()), &options, true).unwrap();
        assert_eq!(
            listed(&files),
            [
                ("README.md", "Markdown", 3),
                ("build/keep/in.rs", "Rust", 1),
                ("main.rs", "Rust", 1),
                ("notes.txt", "Text", 1),
                ("odd/run", "Python", 2),
                ("src/deep/er/mod.rs", "Rust", 1),
                ("src/lib.rs", "Rust", 2),
                ("web/app.ts", "TypeScript", 3),
                ("web/style.css", "SCSS", 1),
            ]
        );
        assert_eq!((scan.skipped.binary, scan.skipped.generated), (1, 1));
        assert_eq!((scan.skipped.vendored, scan.skipped.documentation), (2, 2));
        // `odd/file.xyz`, and the two logs that negated rules keep: one
        // in `.gitignore`, one in a nearer `.ignore`.
        assert_eq!(scan.unrecognized, 3);
        assert!(scan.project_files.is_empty());
        // `linguist-detectable` makes the text files count as code.
        let text = scan.counts.iter().find(|c| c.language.name == "Text");
        assert!(text.unwrap().code);
    }

    #[test]
    fn a_commit_is_read_by_its_own_rules_and_contents() {
        let Some(dir) = repository(&[
            ("a.rs", "one\n"),
            ("b.py", "one\ntwo\n"),
            ("old/c.rs", "gone\n"),
            (".gitignore", "*.py\n"),
            (".gitattributes", "*.rs linguist-language=C\n"),
        ]) else {
            return;
        };
        let dir = dir.path();
        fixture::git(dir, &["add", "--all", "--force"]);
        commit_all(dir, 0);
        // Everything changes after the commit: contents, rules and files.
        fixture::write(
            dir,
            &[
                ("a.rs", "one\ntwo\nthree\n"),
                (".gitignore", "*.rs\n"),
                (".gitattributes", "*.py linguist-vendored\n"),
                ("new.rs", "new\n"),
            ],
        );
        fs::remove_dir_all(dir.join("old")).unwrap();
        let (_, then) = scan(dir, &head(dir), &ScanOptions::default(), true).unwrap();
        assert_eq!(listed(&then), [("a.rs", "C", 1), ("old/c.rs", "C", 1)]);
        // A later commit holds what the working tree does.
        fixture::git(dir, &["add", "--all", "--force"]);
        commit_all(dir, 0);
        let (_, then) = scan(
            dir,
            &git::resolve(dir, "HEAD~1").unwrap(),
            &ScanOptions::default(),
            true,
        )
        .unwrap();
        assert_eq!(listed(&then), [("a.rs", "C", 1), ("old/c.rs", "C", 1)]);
        let (scan, now) = scan(dir, &head(dir), &ScanOptions::default(), true).unwrap();
        assert!(now.is_empty(), "{:?}", listed(&now));
        assert_eq!(scan.skipped.vendored, 1);
    }

    #[test]
    fn rules_above_the_root_come_from_the_commit_too() {
        let Some(dir) = repository(&[
            ("pkg/app/a.rs", "one\n"),
            ("pkg/app/b.py", "one\n"),
            ("pkg/app/c.go", "package c\n"),
            ("pkg/apple/d.rs", "beside\n"),
            (".gitignore", "*.py\n"),
            ("pkg/.gitattributes", "app/*.rs linguist-language=C\n"),
            ("pkg/apple/.gitignore", "*.go\n"),
            ("other/.gitignore", "*.rs\n"),
        ]) else {
            return;
        };
        let dir = dir.path();
        fixture::git(dir, &["add", "--all", "--force"]);
        commit_all(dir, 0);
        let root = dir.join("pkg/app");
        let (scan, files) = scan(&root, &head(&root), &ScanOptions::default(), true).unwrap();
        assert_eq!(listed(&files), [("a.rs", "C", 1), ("c.go", "Go", 1)]);
        assert!(scan.warnings.is_empty(), "{:?}", scan.warnings);
        // A directory the commit does not hold is empty then.
        fs::create_dir(dir.join("later")).unwrap();
        let later = dir.join("later");
        let (scan, files) = scan_at(&later, &ScanOptions::default());
        assert!(files.is_empty() && scan.counts.is_empty());
    }

    /// Scan `root` at HEAD, keeping the files.
    fn scan_at(root: &Path, options: &ScanOptions) -> (Scan, Vec<Measured>) {
        scan(root, &head(root), options, true).unwrap()
    }

    #[test]
    fn problems_in_a_commit_name_it_as_git_does() {
        let Some(dir) = repository(&[
            ("a.rs", "one\n"),
            ("sub/b.rs", "one\n"),
            ("sub/.gitignore", "[z-a]\n*.txt\n"),
            ("sub/.gitattributes", "{a linguist-vendored\n"),
            ("unvisited/.gitignore", "[z-a]\n"),
            ("unvisited/.gitattributes", "{a linguist-vendored\n"),
            (".gitignore", "/unvisited/\n"),
        ]) else {
            return;
        };
        let dir = dir.path();
        fixture::git(dir, &["add", "--all", "--force"]);
        commit_all(dir, 0);
        fixture::git(dir, &["tag", "v1"]);
        let reference = git::resolve(dir, "v1").unwrap();
        let (scan, files) = scan(dir, &reference, &ScanOptions::default(), true).unwrap();
        assert_eq!(listed(&files).len(), 2);
        let warnings: Vec<_> = scan
            .warnings
            .iter()
            .map(|w| (w.path.clone().unwrap(), w.kind))
            .collect();
        assert_eq!(
            warnings,
            [
                (
                    PathBuf::from("v1:sub/.gitattributes"),
                    WarningKind::Attributes
                ),
                (PathBuf::from("v1:sub/.gitignore"), WarningKind::IgnoreRule),
            ]
        );
        let message = &scan.warnings[1].message;
        assert!(
            message.starts_with("v1:sub/.gitignore: line 1: "),
            "{message}"
        );
        // The walker says as much of the files on the disk.
        let (now, _) = scan::walk(dir, &ScanOptions::default(), false).unwrap();
        let kinds: Vec<_> = now.warnings.iter().map(|w| w.kind).collect();
        assert_eq!(kinds, [WarningKind::Attributes, WarningKind::IgnoreRule]);
    }

    #[cfg(unix)]
    #[test]
    fn contents_the_repository_lacks_are_a_warning() {
        let Some(dir) = repository(&[
            ("a.rs", "one\n"),
            ("b.rs", "two\n"),
            ("sub/.gitignore", "*.py\n"),
            ("sub/c.rs", "three\n"),
        ]) else {
            return;
        };
        let dir = dir.path();
        commit_all(dir, 0);
        // As in a partial clone, or a damaged one: the tree names contents
        // that are not there.
        for file in ["HEAD:a.rs", "HEAD:sub/.gitignore"] {
            let id = fixture::git(dir, &["rev-parse", file]);
            let object = dir.join(".git/objects").join(&id[..2]).join(id[2..].trim());
            fs::remove_file(object).unwrap();
        }
        let (scan, files) = scan_at(dir, &ScanOptions::default());
        assert_eq!(
            listed(&files),
            [("b.rs", "Rust", 1), ("sub/c.rs", "Rust", 1)]
        );
        let warnings: Vec<_> = scan.warnings.iter().map(|w| w.message.as_str()).collect();
        assert_eq!(
            warnings,
            [
                "HEAD:a.rs: not in the repository",
                "HEAD:sub/.gitignore: not in the repository"
            ]
        );
        assert!(
            scan.warnings
                .iter()
                .all(|w| w.kind == WarningKind::Unreadable)
        );
    }

    /// Check that the commit HEAD names in `root` scans as `root` itself
    /// does, and return the files counted.
    fn scanned_alike(root: &Path) -> Vec<(String, &'static str, u64)> {
        let options = ScanOptions {
            skip_repositories: true,
            ..ScanOptions::default()
        };
        let (now, now_files) = scan::walk(root, &options, true).unwrap();
        let (then, then_files) = scan_at(root, &options);
        assert_eq!(found(&then), found(&now), "{}", root.display());
        assert_eq!(
            listed(&then_files),
            listed(&now_files),
            "{}",
            root.display()
        );
        assert!(then.warnings.is_empty(), "{:?}", then.warnings);
        let files = then_files.iter();
        files
            .map(|file| (file.path.clone(), file.language.name, file.stats.lines))
            .collect()
    }

    #[test]
    fn rules_above_the_repository_apply_as_they_are_now() {
        // A repository inside another: the walker reads the ignore and
        // exclude files of every directory above, and so must the commit.
        let Some(outer) = repository(&[
            (".gitignore", "*.py\n*.css\n"),
            (".ignore", "!kept.py\n"),
            (".git/info/exclude", "*.go\n"),
            ("in/.gitignore", "*.ts\n"),
            ("in/repo/.gitignore", "!c.css\n"),
            ("in/repo/a.rs", "fn a() {}\n"),
            ("in/repo/b.py", "b = 1\n"),
            ("in/repo/kept.py", "k = 1\n"),
            ("in/repo/c.css", "c {}\n"),
            ("in/repo/sub/d.ts", "let d;\n"),
            ("in/repo/sub/e.go", "package e\n"),
            ("in/repo/sub/f.rs", "fn f() {}\n"),
        ]) else {
            return;
        };
        let inner = outer.path().join("in/repo");
        fixture::git(&inner, &["init"]);
        fixture::git(&inner, &["add", "--all", "--force"]);
        commit_all(&inner, 0);
        assert_eq!(
            scanned_alike(&inner),
            [
                (String::from("a.rs"), "Rust", 1),
                (String::from("c.css"), "CSS", 1),
                (String::from("kept.py"), "Python", 1),
                (String::from("sub/f.rs"), "Rust", 1),
            ]
        );
        assert_eq!(
            scanned_alike(&inner.join("sub")),
            [(String::from("f.rs"), "Rust", 1)]
        );
    }

    #[test]
    fn an_exclude_file_the_walker_does_not_find_is_not_read() {
        let Some(holder) = repository(&[]) else {
            return;
        };
        // The repository is kept apart from its working tree, behind a
        // `.git` file, where the walker does not look for an exclude file.
        fixture::git(
            holder.path(),
            &["init", "--separate-git-dir", "store", "work"],
        );
        fixture::write(
            holder.path(),
            &[("work/a.py", "a = 1\n"), ("store/info/exclude", "*.py\n")],
        );
        let work = holder.path().join("work");
        fixture::git(&work, &["add", "--all", "--force"]);
        commit_all(&work, 0);
        assert_eq!(scanned_alike(&work), [(String::from("a.py"), "Python", 1)]);
    }

    #[cfg(unix)]
    #[test]
    fn a_partial_clone_goes_without_the_contents_it_lacks() {
        let Some(origin) = repository(&[("a.rs", "one\n"), ("sub/b.rs", "two\n")]) else {
            return;
        };
        commit_all(origin.path(), 0);
        fixture::write(origin.path(), &[("a.rs", "one\nmore\n"), ("c.rs", "new\n")]);
        commit_all(origin.path(), 0);
        fixture::git(origin.path(), &["config", "uploadpack.allowFilter", "true"]);
        let holder = tempfile::TempDir::new().unwrap();
        let url = format!("file://{}", origin.path().display());
        fixture::git(
            holder.path(),
            &["clone", "--filter=blob:none", &url, "clone"],
        );
        // Nothing can be fetched now, by a git of any age.
        drop(origin);
        let clone = holder.path().join("clone");
        let options = ScanOptions::default();

        // The clone holds the files checked out, and not what `a.rs` was.
        let before = git::resolve(&clone, "HEAD~1").unwrap();
        let (then, files) = scan(&clone, &before, &options, true).unwrap();
        assert_eq!(listed(&files), [("sub/b.rs", "Rust", 1)]);
        let warnings: Vec<_> = then.warnings.iter().map(|w| w.message.as_str()).collect();
        assert_eq!(warnings, ["HEAD~1:a.rs: not in the repository"]);
        let (now, files) = scan_at(&clone, &options);
        assert_eq!(files.len(), 3);
        assert!(now.warnings.is_empty(), "{:?}", now.warnings);
    }

    #[test]
    fn a_bad_glob_or_no_repository_is_an_error() {
        let Some(dir) = repository(&[("a.rs", "one\n")]) else {
            return;
        };
        commit_all(dir.path(), 0);
        let reference = head(dir.path());
        let bad = ScanOptions {
            include: vec![String::from("a[")],
            ..ScanOptions::default()
        };
        let result = scan(dir.path(), &reference, &bad, false);
        assert!(matches!(result, Err(Error::Glob { .. })));
        let Some(outside) = fixture::outside_any_repository() else {
            return;
        };
        let result = scan(outside.path(), &reference, &ScanOptions::default(), false);
        assert!(matches!(
            result,
            Err(Error::Compare {
                problem: Problem::NotARepository,
                ..
            })
        ));
    }
}
