# brx

A Rust CLI that prints the language breakdown of a directory. What it does
and how to use it are in [README.md](README.md); this file covers how the code
is organized and the conventions to keep.

## Layout

The package, library and binary are all named `brx`.
Each module owns one concern, and data flows one way through them:

- `src/main.rs` parses arguments, measures the terminal stdout writes to,
  calls `run`, maps errors to an exit code.
  Nothing else lives here.
- `src/lib.rs` has `analyze`, which checks the root and scans it,
  `analyze_workspace`, which scans each repository in it,
  `projects`, `git_summary` and `git_activity`, which inspect it further,
  `analyze_commit` and `compare`, which scan what it held at a commit,
  and `run`, which wires the modules together for the binary: one scan and
  a report with the sections asked for, a scan per repository and an
  overview, or with `--compare` a scan per commit and a comparison or a
  trend. `run` decides when git is asked and which of its problems are
  warnings: one that keeps a commit from being read is an error. It writes
  only to the `out` and `warn` writers it is given, never to stdout/stderr
  directly. The modules are private: the public API is those functions and
  the types their signatures and results name, re-exported from the crate
  root.
- `src/cli.rs` defines the clap `Args`, with a `Default` for Rust callers,
  and the `Format`, `Unit`, `GroupBy` and `Sort` it chooses from.
- `src/language.rs` holds the `LANGUAGES` table, the `HEURISTICS` for
  shared extensions, and detection (`may_identify`, `identify`, `named`).
- `src/classify.rs` decides what is left out whatever its language
  (binary, generated, vendored, documentation) and reads Linguist
  overrides from `.gitattributes` (`Attributes`), on the disk or given
  from a commit.
- `src/scan.rs` walks the tree in parallel and returns raw `Scan` counts by
  group and language. `measure` decides, from one bounded sample per file,
  whether a file is skipped, unrecognized or counted, whatever the file is
  read from. It also keeps the paths of the project files it meets, and of
  the working trees it is asked to leave out, outside vendored
  directories, and, for a comparison, each counted file with a hash of its
  contents.
  The scan neither filters by kind or `--language` nor ranks: that is
  reporting.
- `src/snapshot.rs` scans what the directory held at a commit into the
  same `Scan`, with the same `measure`. Its `Chooser` picks the files the
  walker would, by the commit's own ignore files and those the walker
  reads above the repository, so whatever changes how the walk chooses
  files changes there too: the tests that a commit scans as its checkout
  does hold the two together.
- `src/compare.rs` pairs the files of two scans into the `Comparison` of
  a commit with the directory as it is: what was edited, added, removed
  or moved.
- `src/project/` finds projects from those files (`mod.rs`: `detect`, and
  `Tree`, which reads only files the scan chose and license files that
  manifests name), with one submodule per ecosystem and `license.rs` for
  license files. It parses and never runs anything; each fact names the
  file it came from.
- `src/git/` runs the `git` program with the environment isolated, kept
  from fetching, and only commands that read (`mod.rs`, which also tells
  the `Problem`s apart and reads a repository's last commit). It collects
  recent commits as an `Activity` (`activity.rs`) and the branch, history
  and changes as a `GitSummary` (`summary.rs`), and reads a commit
  (`tree.rs`: the `Reference` a name resolves to, the files of its tree,
  and their contents from one `git cat-file`), or the `Problem` that
  stopped it, as the [README](README.md#git) lists.
- `src/workspace.rs` finds the working trees in a directory, at any depth,
  with the walker a scan uses, and scans each without the working trees
  inside it, which that scan finds for it to scan in turn: the `Workspace`
  behind `--repos`.
- `src/report/` turns scans into ranked reports (`mod.rs`: the `Selection`
  of what is covered and measured, `Report` by language or directory with
  its sections, `Overview` of repositories; `compare.rs`: the `Delta` of
  a comparison and the `Trend` across commits) and renders them
  (`text.rs`, `json.rs`). All wording of the output lives in the
  renderers.
- `src/error.rs` is the single `Error` enum for failures that stop a run,
  and for `--strict`'s failure after the report.
  Its `Display` leaves the cause to `source`; `main` prints both.
  A problem that only leaves something out of the totals (an unreadable file
  or subdirectory, an ignore or attributes rule that does not parse) is not
  an error: it goes in `Scan::warnings` and prints as a warning, best-effort.
  So does a git `Problem` with `--git` or `--activity`, a file of a
  commit that cannot be read, and a repository of an overview that cannot
  be scanned.

## Conventions

- Adding a language is one `lang(...)` entry in `LANGUAGES`, kept in byte
  order by name, with `.filenames(...)`, `.families(...)` and
  `.interpreters(...)` when it has them. Extensions are lowercase and
  without the leading dot, and may be compound (`tf.json`). An extension
  several languages share belongs to its fallback language, and the others
  claim it through `HEURISTICS`. Unit tests reject unsorted names and any
  extension, file name or interpreter claimed twice.
- Renderers take a `&Report`, `&Overview`, `&Delta` or `&Trend` and
  `&mut impl Write` and return `io::Result`. They print what the report
  holds and take no options of their own, except the line width the text
  renderers fit their text to, as the [README](README.md#usage) describes.
- Keep the [JSON contract](README.md#json): new fields and reports are
  added to the shape, and a change that would break a consumer of it needs
  a new schema version.
- A report holds each row's name and share, and the sections a flag of
  their own asks for (`activity`, `git`, `projects`); everything else is
  detail, kept only with `-l`. A new field goes in `RowDetail` (per language),
  `GroupDetail` (per directory, repository or commit) or `Summary` (whole
  scan), which JSON then writes on its own. A comparison holds each row's
  name and change, the change in all and the count of changed files, and
  keeps the rest in `ChangeDetail`, `GroupChangeDetail` and `DeltaDetail`.
  Text shows a chosen few details, so a new one appears there only if a
  text renderer learns it. A field goes in a row itself only if it is part
  of the ranking.
- Doc comments say what an item is for, in one sentence. Every type and
  function outside tests has one, and so does every `pub` field and variant.
  Trait implementations and `main` rely on the docs of their trait and crate.
  The `missing_docs` lint enforces this for the public API.
- I/O errors become `Error` explicitly, with `map_err` at the call site.
  There is no `From<io::Error>`, so `?` cannot mislabel one.
- Unit tests sit in each module's `tests` submodule; end-to-end behavior is
  tested through the binary in `tests/cli.rs` with the `fixture` helper.
  Tests that need an unreadable path go through `while_unreadable`, or
  `with_mode` for other permission bits, which skip them for a user that
  permissions do not stop, such as root.
  Tests that need git history build it with `repository` and `commit_all`,
  and skip when `repository` finds no git; unit tests in `src/git/` use
  its `fixture` module the same way. Tests of a git that fails, or of
  whether git runs at all, put a `fake_git` on the search path. Tests that depend on permissions
  or on how paths print are `#[cfg(unix)]`, and those that need a
  pseudo-terminal are Linux-only; CI runs the rest on Linux, macOS and
  Windows, and on the `rust-version` in Cargo.toml.
- Before finishing a change: `cargo fmt`, `cargo clippy --all-targets` with no
  warnings, and `cargo test`. CI runs the same three and fails on any
  warning.
