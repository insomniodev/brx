//! Walking a directory and tallying its files by group and language.

use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use ignore::overrides::{Override, OverrideBuilder};
use ignore::{DirEntry, ParallelVisitor, ParallelVisitorBuilder, WalkBuilder, WalkState};
use serde::{Serialize, Serializer};

use crate::Error;
use crate::classify::{self, Attributes, Overrides, Skip};
use crate::language::{self, Language};
use crate::project;

/// How many bytes from the start of a file classification and detection see.
const SAMPLE_LEN: usize = 8 * 1024;

/// What a scan visits and how it groups what it counts.
#[derive(Debug, Clone, Default)]
pub struct ScanOptions {
    /// Visit hidden files and directories too.
    pub hidden: bool,
    /// Disregard `.gitignore`, `.ignore` and git exclude rules.
    pub no_ignore: bool,
    /// Globs a file must match one of to be counted, when there are any.
    pub include: Vec<String>,
    /// Globs whose matching files and directories are skipped, whatever
    /// `include` says.
    pub exclude: Vec<String>,
    /// Group counts by the directories this many levels below the root,
    /// rather than all under `.`.
    pub depth: Option<usize>,
}

/// Totals for a set of files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Stats {
    /// Number of files.
    pub files: u64,
    /// Physical lines, counting blank lines and comments.
    pub lines: u64,
    /// Size in bytes.
    pub bytes: u64,
}

impl Stats {
    /// Add `other` to these totals.
    pub fn add(&mut self, other: Stats) {
        self.files += other.files;
        self.lines += other.lines;
        self.bytes += other.bytes;
    }
}

/// The totals of one language's files in one group.
#[derive(Debug, Clone)]
pub struct Count {
    /// The group's path below the root, `/`-separated, or `.` for files
    /// directly in the root and for every file when not grouping.
    pub group: String,
    /// The files' language.
    pub language: &'static Language,
    /// Whether the files count as code: their language's kind decides,
    /// unless `.gitattributes` sets `linguist-detectable`.
    pub code: bool,
    /// The files' totals.
    pub stats: Stats,
}

/// Files left out of the totals, by why, whatever their language.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Skipped {
    /// Files whose content is not text.
    pub binary: u64,
    /// Files a tool wrote, by their name, their header or `.gitattributes`.
    pub generated: u64,
    /// Files in a dependency directory, or so marked in `.gitattributes`.
    pub vendored: u64,
    /// Files `.gitattributes` marks as documentation.
    pub documentation: u64,
}

impl Skipped {
    /// Count one more file skipped for `why`.
    fn add(&mut self, why: Skip) {
        *match why {
            Skip::Binary => &mut self.binary,
            Skip::Generated => &mut self.generated,
            Skip::Vendored => &mut self.vendored,
            Skip::Documentation => &mut self.documentation,
        } += 1;
    }

    /// Fold in another set of skipped counts.
    fn merge(&mut self, other: Skipped) {
        self.binary += other.binary;
        self.generated += other.generated;
        self.vendored += other.vendored;
        self.documentation += other.documentation;
    }
}

/// The kinds of problem that leave something out of the totals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningKind {
    /// A file, directory or repository could not be read.
    Unreadable,
    /// A rule in an ignore file could not be parsed.
    IgnoreRule,
    /// A `.gitattributes` file could not be read or parsed.
    Attributes,
    /// Git could not say what was asked of it.
    Git,
    /// The walk met another problem, such as a symbolic link loop.
    Other,
}

/// A problem that left something out of the totals without stopping the scan.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Warning {
    /// The path the problem is about, when there is one.
    #[serde(serialize_with = "lossy")]
    pub path: Option<PathBuf>,
    /// What went wrong.
    pub kind: WarningKind,
    /// The whole problem in words, naming the path.
    pub message: String,
}

impl Warning {
    /// A warning that `path` could not be read, for `reason`.
    pub fn unreadable(path: PathBuf, reason: &dyn fmt::Display) -> Warning {
        Warning {
            message: format!("{}: {reason}", path.display()),
            path: Some(path),
            kind: WarningKind::Unreadable,
        }
    }

    /// The warnings for one problem the walker reports, which may bundle
    /// several, as an ignore file with more than one bad rule does.
    fn from_walk(error: ignore::Error, warnings: &mut Vec<Warning>) {
        if let ignore::Error::Partial(errors) = error {
            for error in errors {
                Warning::from_walk(error, warnings);
            }
            return;
        }
        let (mut path, mut kind, mut inner) = (None, WarningKind::Other, &error);
        loop {
            match inner {
                ignore::Error::WithPath { path: p, err } => {
                    path.get_or_insert_with(|| p.clone());
                    inner = err;
                }
                ignore::Error::WithDepth { err, .. }
                | ignore::Error::WithLineNumber { err, .. } => {
                    inner = err;
                }
                ignore::Error::Io(_) => {
                    kind = WarningKind::Unreadable;
                    break;
                }
                ignore::Error::Glob { .. } => {
                    kind = WarningKind::IgnoreRule;
                    break;
                }
                ignore::Error::Loop { child, .. } => {
                    path.get_or_insert_with(|| child.clone());
                    break;
                }
                _ => break,
            }
        }
        warnings.push(Warning {
            path,
            kind,
            message: error.to_string(),
        });
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// Write a path as a string, replacing what is not UTF-8.
fn lossy<S: Serializer>(path: &Option<PathBuf>, serializer: S) -> Result<S::Ok, S::Error> {
    match path {
        Some(path) => serializer.serialize_str(&path.to_string_lossy()),
        None => serializer.serialize_none(),
    }
}

/// Everything a walk found.
#[derive(Debug, Clone, Default)]
pub struct Scan {
    /// Totals by group and language, sorted by group, then language name,
    /// then code before not.
    pub counts: Vec<Count>,
    /// Files that matched no known language.
    pub unrecognized: u64,
    /// Files left out whatever their language.
    pub skipped: Skipped,
    /// Problems met along the way, sorted so they print the same every run.
    pub warnings: Vec<Warning>,
    /// Files that may show a project, such as manifests, lock files and
    /// license files, outside vendored directories: relative to the root,
    /// sorted and each once.
    pub project_files: Vec<PathBuf>,
}

/// Walk `root` on several threads as `options` say, skipping `.git`
/// directories, and tally every recognized file that classification keeps.
pub fn scan(root: &Path, options: &ScanOptions) -> Result<Scan, Error> {
    let mut builder = WalkBuilder::new(root);
    // Honor `.gitignore` even when `root` is not inside a git repository.
    builder
        .require_git(false)
        .hidden(!options.hidden)
        .overrides(overrides(root, options)?)
        .filter_entry(|entry| entry.file_name() != ".git");
    if options.no_ignore {
        builder
            .ignore(false)
            .git_ignore(false)
            .git_global(false)
            .git_exclude(false)
            .parents(false);
    }

    let context = Context {
        root,
        depth: options.depth,
        attributes: Attributes::new(root),
    };
    let shared = Mutex::new(Tally::default());
    builder.build_parallel().visit(&mut VisitorBuilder {
        context: &context,
        shared: &shared,
    });
    // `visit` returns once every thread has finished and dropped its
    // `Visitor`, and dropping one merges its tally: `shared` is now complete.
    let mut tally = shared.into_inner().expect("a walker thread panicked");
    for (path, reason) in context.attributes.into_problems() {
        let mut warning = Warning::unreadable(path, &reason);
        warning.kind = WarningKind::Attributes;
        tally.warnings.push(warning);
    }
    Ok(tally.into_scan())
}

/// The walker's overrides for `include` and `exclude`: the latter added last,
/// so that they win.
fn overrides(root: &Path, options: &ScanOptions) -> Result<Override, Error> {
    let mut builder = OverrideBuilder::new(root);
    let globs = options.include.iter().map(|glob| (glob, glob.clone()));
    let negated = options
        .exclude
        .iter()
        .map(|glob| (glob, format!("!{glob}")));
    for (glob, line) in globs.chain(negated) {
        builder.add(&line).map_err(|source| Error::Glob {
            glob: glob.clone(),
            source,
        })?;
    }
    builder.build().map_err(|source| Error::Glob {
        glob: [&options.include[..], &options.exclude[..]]
            .concat()
            .join(" "),
        source,
    })
}

/// Fail as a scan with `options` would if one of its globs does not parse,
/// for callers that may not get to scan anything.
pub fn check_globs(options: &ScanOptions) -> Result<(), Error> {
    overrides(Path::new("."), options).map(drop)
}

/// What every walker thread needs to know about the scan.
struct Context<'a> {
    /// The directory being scanned, as the walker was given it.
    root: &'a Path,
    /// How many directory levels a group reaches, when grouping.
    depth: Option<usize>,
    /// The `.gitattributes` rules under `root`.
    attributes: Attributes,
}

/// What became of one file.
enum Outcome {
    /// It was counted for this language, as code or not.
    Counted(&'static Language, bool, Stats),
    /// It matched no known language.
    Unrecognized,
    /// It was left out whatever its language.
    Skipped(Skip),
}

/// The key a [`Tally`] keeps totals under: group, language name and
/// whether the files count as code.
type Key = (String, &'static str, bool);

/// Running totals, kept per thread and merged when each thread finishes.
#[derive(Default)]
struct Tally {
    totals: HashMap<Key, (&'static Language, Stats)>,
    unrecognized: u64,
    skipped: Skipped,
    warnings: Vec<Warning>,
    project_files: Vec<PathBuf>,
}

impl Tally {
    /// Count one entry from the walk, or note why it could not be counted.
    fn record(&mut self, entry: Result<DirEntry, ignore::Error>, context: &Context) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => return Warning::from_walk(error, &mut self.warnings),
        };
        // An entry can arrive intact and still carry a problem: a directory
        // whose ignore file has a rule that could not be parsed.
        if let Some(error) = entry.error() {
            Warning::from_walk(error.clone(), &mut self.warnings);
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            return;
        }
        let path = entry.path();
        let relative = path.strip_prefix(context.root).unwrap_or(path);
        // Dependencies bring manifests of their own, which are not projects.
        if project::is_project_file(entry.file_name())
            && !is_vendored(relative, &context.attributes.lookup(path))
        {
            self.project_files.push(relative.to_path_buf());
        }
        match measure(path, relative, &context.attributes) {
            Ok(Outcome::Counted(language, code, stats)) => {
                let group = group(relative, context.depth);
                self.add((group, language.name, code), language, stats);
            }
            Ok(Outcome::Unrecognized) => self.unrecognized += 1,
            Ok(Outcome::Skipped(why)) => self.skipped.add(why),
            Err(error) => self
                .warnings
                .push(Warning::unreadable(entry.into_path(), &error)),
        }
    }

    /// Add `stats` to the running total under `key`.
    fn add(&mut self, key: Key, language: &'static Language, stats: Stats) {
        let (_, total) = self
            .totals
            .entry(key)
            .or_insert((language, Stats::default()));
        total.add(stats);
    }

    /// Fold another thread's tally into this one.
    fn merge(&mut self, other: Tally) {
        for (key, (language, stats)) in other.totals {
            self.add(key, language, stats);
        }
        self.unrecognized += other.unrecognized;
        self.skipped.merge(other.skipped);
        self.warnings.extend(other.warnings);
        self.project_files.extend(other.project_files);
    }

    /// Consume the finished tally and turn it into the public result.
    fn into_scan(mut self) -> Scan {
        // Threads finish in any order; sort so results print the same every run.
        self.warnings.sort();
        self.project_files.sort();
        self.project_files.dedup();
        let mut counts: Vec<_> = self
            .totals
            .into_iter()
            .map(|((group, _, code), (language, stats))| Count {
                group,
                language,
                code,
                stats,
            })
            .collect();
        counts.sort_by(|a, b| {
            let key = |c: &Count| (c.group.clone(), c.language.name, !c.code);
            key(a).cmp(&key(b))
        });
        Scan {
            counts,
            unrecognized: self.unrecognized,
            skipped: self.skipped,
            warnings: self.warnings,
            project_files: self.project_files,
        }
    }
}

/// The group a file at `relative` belongs to: up to `depth` of its parent
/// directories joined by `/`, or `.` when it has none or there is no
/// grouping.
fn group(relative: &Path, depth: Option<usize>) -> String {
    let Some(depth) = depth else {
        return String::from(".");
    };
    let parents: Vec<_> = relative
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        })
        .take(depth)
        .collect();
    if parents.is_empty() {
        String::from(".")
    } else {
        parents.join("/")
    }
}

/// Hands each walker thread its own [`Visitor`].
struct VisitorBuilder<'s> {
    context: &'s Context<'s>,
    shared: &'s Mutex<Tally>,
}

impl<'s> ParallelVisitorBuilder<'s> for VisitorBuilder<'s> {
    fn build(&mut self) -> Box<dyn ParallelVisitor + 's> {
        Box::new(Visitor {
            tally: Tally::default(),
            context: self.context,
            shared: self.shared,
        })
    }
}

/// Tallies one thread's entries, then merges them into the shared total.
struct Visitor<'s> {
    tally: Tally,
    context: &'s Context<'s>,
    shared: &'s Mutex<Tally>,
}

impl ParallelVisitor for Visitor<'_> {
    fn visit(&mut self, entry: Result<DirEntry, ignore::Error>) -> WalkState {
        self.tally.record(entry, self.context);
        WalkState::Continue
    }
}

impl Drop for Visitor<'_> {
    fn drop(&mut self) {
        let tally = std::mem::take(&mut self.tally);
        // A poisoned lock means another thread panicked; `scan` reports that.
        if let Ok(mut shared) = self.shared.lock() {
            shared.merge(tally);
        }
    }
}

/// Classify the file at `path`, `relative` to the root, and measure it if it
/// is kept and recognized. Only a file whose name or `.gitattributes` could
/// give it a language is opened, and only one sample of it is inspected.
fn measure(path: &Path, relative: &Path, attributes: &Attributes) -> io::Result<Outcome> {
    let overrides = attributes.lookup(path);
    if is_vendored(relative, &overrides) {
        return Ok(Outcome::Skipped(Skip::Vendored));
    }
    if overrides.documentation == Some(true) {
        return Ok(Outcome::Skipped(Skip::Documentation));
    }
    let generated = |sample: &[u8]| {
        overrides
            .generated
            .unwrap_or_else(|| classify::is_generated(relative, sample))
    };
    if generated(&[]) {
        return Ok(Outcome::Skipped(Skip::Generated));
    }
    // A language `.gitattributes` names that brx does not know is no override.
    let forced = overrides.language.as_deref().and_then(language::named);
    if forced.is_none() && !language::may_identify(path) {
        return Ok(Outcome::Unrecognized);
    }

    let mut reader = BufReader::with_capacity(64 * 1024, File::open(path)?);
    let sample = fill(&mut reader)?;
    let sample = &sample[..sample.len().min(SAMPLE_LEN)];
    if classify::is_binary(sample) {
        return Ok(Outcome::Skipped(Skip::Binary));
    }
    if generated(sample) {
        return Ok(Outcome::Skipped(Skip::Generated));
    }
    let Some(language) = forced.or_else(|| language::identify(path, sample)) else {
        return Ok(Outcome::Unrecognized);
    };
    let code = overrides
        .detectable
        .unwrap_or_else(|| language.kind.is_code());
    let (lines, bytes) = count_lines(reader)?;
    let stats = Stats {
        files: 1,
        lines,
        bytes,
    };
    Ok(Outcome::Counted(language, code, stats))
}

/// Whether the file `relative` to the root is vendored: as its
/// `.gitattributes` `overrides` say, else by its directories.
fn is_vendored(relative: &Path, overrides: &Overrides) -> bool {
    overrides
        .vendored
        .unwrap_or_else(|| classify::is_vendored(relative))
}

/// Fill `reader`'s buffer, without consuming it, retrying an interrupted read.
fn fill(reader: &mut BufReader<File>) -> io::Result<&[u8]> {
    loop {
        match reader.fill_buf() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            // Reborrowing here, rather than returning the first result,
            // keeps the borrow checker content with the loop.
            Ok(_) => return reader.fill_buf(),
            Err(error) => return Err(error),
        }
    }
}

/// Count lines and bytes; a final line without a trailing newline still counts.
fn count_lines(mut reader: impl Read) -> io::Result<(u64, u64)> {
    let mut buffer = [0u8; 64 * 1024];
    let (mut lines, mut bytes) = (0u64, 0u64);
    let mut last = b'\n';
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let chunk = &buffer[..read];
        lines += chunk.iter().filter(|&&b| b == b'\n').count() as u64;
        bytes += read as u64;
        last = chunk[read - 1];
    }
    if last != b'\n' {
        lines += 1;
    }
    Ok((lines, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rust() -> &'static Language {
        language::named("Rust").unwrap()
    }

    fn stats(files: u64, lines: u64, bytes: u64) -> Stats {
        Stats {
            files,
            lines,
            bytes,
        }
    }

    #[test]
    fn counts_lines_with_and_without_trailing_newline() {
        assert_eq!(count_lines(&b""[..]).unwrap(), (0, 0));
        assert_eq!(count_lines(&b"a\nb\n"[..]).unwrap(), (2, 4));
        assert_eq!(count_lines(&b"a\nb"[..]).unwrap(), (2, 3));
        assert_eq!(count_lines(&b"\n\n"[..]).unwrap(), (2, 2));
    }

    #[test]
    fn warnings_come_out_sorted_whatever_order_threads_merged_in() {
        let unreadable = |path: &str| Warning::unreadable(PathBuf::from(path), &"denied");
        let other = |message: &str| Warning {
            path: None,
            kind: WarningKind::Other,
            message: message.into(),
        };
        let mut tally = Tally::default();
        tally.warnings.extend([unreadable("b.rs"), other("z")]);
        let mut second = Tally::default();
        second.warnings.extend([unreadable("a.rs"), other("y")]);
        tally.merge(second);
        assert_eq!(
            tally.into_scan().warnings,
            [
                other("y"),
                other("z"),
                unreadable("a.rs"),
                unreadable("b.rs")
            ]
        );
    }

    #[test]
    fn merging_adds_totals_per_group_and_language() {
        let key = |group: &str| (group.to_owned(), "Rust", true);
        let mut tally = Tally::default();
        tally.add(key("src"), rust(), stats(1, 10, 100));
        tally.skipped.add(Skip::Binary);
        let mut other = Tally::default();
        other.add(key("src"), rust(), stats(2, 5, 50));
        other.add(key("."), rust(), stats(1, 1, 1));
        other.unrecognized = 3;
        other.skipped.add(Skip::Binary);
        tally.merge(other);

        let scan = tally.into_scan();
        let counts: Vec<_> = scan
            .counts
            .iter()
            .map(|c| (c.group.as_str(), c.language.name, c.stats))
            .collect();
        assert_eq!(
            counts,
            [
                (".", "Rust", stats(1, 1, 1)),
                ("src", "Rust", stats(3, 15, 150))
            ]
        );
        assert_eq!(scan.unrecognized, 3);
        assert_eq!(scan.skipped.binary, 2);
    }

    #[test]
    fn project_files_come_out_sorted_and_once_whatever_order_threads_merged_in() {
        let mut tally = Tally::default();
        tally
            .project_files
            .extend([PathBuf::from("b/go.mod"), PathBuf::from("Cargo.toml")]);
        let mut second = Tally::default();
        second
            .project_files
            .extend([PathBuf::from("a/pom.xml"), PathBuf::from("b/go.mod")]);
        tally.merge(second);
        assert_eq!(
            tally.into_scan().project_files,
            ["Cargo.toml", "a/pom.xml", "b/go.mod"].map(PathBuf::from)
        );
    }

    #[test]
    fn collects_project_files_outside_vendored_directories() {
        let dir = tempfile::TempDir::new().unwrap();
        let files = [
            ("Cargo.toml", "[package]\n"),
            ("LICENSE", "x\n"),
            ("web/package.json", "{}\n"),
            ("web/yarn.lock", "\n"),
            ("web/node_modules/x/package.json", "{}\n"),
            ("vendor/go.mod", "module v\n"),
            ("kept/vendor/pom.xml", "<project/>\n"),
            ("gen/main.tf", "\n"),
            ("src/main.rs", "fn main() {}\n"),
            (
                ".gitattributes",
                "kept/vendor/** -linguist-vendored\ngen/** linguist-vendored\n",
            ),
        ];
        for (path, contents) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        let scan = scan(dir.path(), &ScanOptions::default()).unwrap();
        assert_eq!(
            scan.project_files,
            [
                "Cargo.toml",
                "LICENSE",
                "kept/vendor/pom.xml",
                "web/package.json",
                "web/yarn.lock"
            ]
            .map(PathBuf::from)
        );
        // Collecting them leaves the counts alone.
        let tomls = scan.counts.iter().filter(|c| c.language.name == "TOML");
        assert_eq!(tomls.map(|c| c.stats.files).sum::<u64>(), 1);
    }

    #[test]
    fn groups_reach_up_to_depth_parent_directories() {
        let group = |path: &str, depth| group(Path::new(path), depth);
        assert_eq!(group("a/b/c/main.rs", None), ".");
        assert_eq!(group("main.rs", Some(1)), ".");
        assert_eq!(group("a/main.rs", Some(1)), "a");
        assert_eq!(group("a/b/c/main.rs", Some(1)), "a");
        assert_eq!(group("a/b/c/main.rs", Some(2)), "a/b");
        assert_eq!(group("a/main.rs", Some(3)), "a");
    }

    #[test]
    fn walk_warnings_name_their_path_and_kind() {
        let io = ignore::Error::Io(io::Error::from(io::ErrorKind::PermissionDenied));
        let error = ignore::Error::WithDepth {
            depth: 1,
            err: Box::new(ignore::Error::WithPath {
                path: PathBuf::from("./locked"),
                err: Box::new(io),
            }),
        };
        let mut warnings = Vec::new();
        Warning::from_walk(error, &mut warnings);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].path, Some(PathBuf::from("./locked")));
        assert_eq!(warnings[0].kind, WarningKind::Unreadable);
        assert!(warnings[0].message.starts_with("./locked: "));
    }
}
