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
- `src/lib.rs` has `analyze`, which checks the root and scans it, and
  `run`, which wires the modules together for the binary: one scan and a
  report, or a scan per repository and an overview. `run` writes only to
  the `out` and `warn` writers it is given, never to stdout/stderr
  directly. The modules are private: the public API is `run`, `analyze`
  and the types their signatures and results name, re-exported from the
  crate root.
- `src/cli.rs` defines the clap `Args`, with a `Default` for Rust callers,
  and the `Format`, `Unit` and `GroupBy` it chooses from.
- `src/language.rs` holds the `LANGUAGES` table, the `HEURISTICS` for
  shared extensions, and detection (`may_identify`, `identify`, `named`).
- `src/classify.rs` decides what is left out whatever its language
  (binary, generated, vendored, documentation) and reads Linguist
  overrides from `.gitattributes` (`Attributes`).
- `src/scan.rs` walks the tree in parallel and returns raw `Scan` counts by
  group and language. `measure` decides, from one bounded sample per file,
  whether a file is skipped, unrecognized or counted. The scan neither
  filters by kind or `--language` nor ranks: that is reporting.
- `src/git/` runs the `git` program with the environment isolated
  (`mod.rs`, which also reads a repository's last commit) and collects
  recent commits as an `Activity` (`activity.rs`), or `None` in the cases
  the [README](README.md#activity) lists.
- `src/workspace.rs` finds the working trees directly inside a directory,
  for `--repos`.
- `src/report/` turns scans into ranked reports (`mod.rs`: the `Selection`
  of what is covered and measured, `Report` by language or directory,
  `Workspace` of repositories) and renders them (`text.rs`, `json.rs`).
  All wording of the output lives in the renderers.
- `src/error.rs` is the single `Error` enum for failures that stop a run,
  and for `--strict`'s failure after the report.
  Its `Display` leaves the cause to `source`; `main` prints both.
  A problem that only leaves something out of the totals (an unreadable file
  or subdirectory, an ignore or attributes rule that does not parse) is not
  an error: it goes in `Scan::warnings` and prints as a warning, best-effort.

## Conventions

- Adding a language is one `lang(...)` entry in `LANGUAGES`, kept in byte
  order by name, with `.filenames(...)`, `.families(...)` and
  `.interpreters(...)` when it has them. Extensions are lowercase and
  without the leading dot, and may be compound (`tf.json`). An extension
  several languages share belongs to its fallback language, and the others
  claim it through `HEURISTICS`. Unit tests reject unsorted names and any
  extension, file name or interpreter claimed twice.
- Renderers take a `&Report` or `&Workspace` and `&mut impl Write` and
  return `io::Result`. They print what the report holds and take no
  options of their own, except the line width the text renderers fit their
  text to, as the [README](README.md#usage) describes, and whether
  `write_json` may use the brx 0.1 shape.
- Keep the [JSON contracts](README.md#json): nothing is added to the brx 0.1
  shape, new fields and reports go in the versioned one, and a change that
  would break a consumer of that needs a new schema version.
- A report holds each row's name and share; everything else is detail,
  kept only with `-l`. A new field goes in `RowDetail` (per language),
  `GroupDetail` (per directory or repository) or `Summary` (whole scan),
  which versioned JSON then writes on its own. Text shows a chosen few
  details, so a new one appears there only if a text renderer learns it. A
  field goes in a row itself only if it is part of the ranking.
- Doc comments say what an item is for, in one sentence. Every type and
  function outside tests has one, and so does every `pub` field and variant.
  Trait implementations and `main` rely on the docs of their trait and crate.
  The `missing_docs` lint enforces this for the public API.
- I/O errors become `Error` explicitly, with `map_err` at the call site.
  There is no `From<io::Error>`, so `?` cannot mislabel one.
- Unit tests sit in each module's `tests` submodule; end-to-end behavior is
  tested through the binary in `tests/cli.rs` with the `fixture` helper.
  Tests that need an unreadable path go through `while_unreadable`, which
  skips them for a user that permissions do not stop, such as root.
  Tests that need git history build it with `repository` and `commit_all`,
  and skip when `repository` finds no git. Tests that depend on permissions
  or on how paths print are `#[cfg(unix)]`, and those that need a
  pseudo-terminal are Linux-only; CI runs the rest on Linux, macOS and
  Windows, and on the `rust-version` in Cargo.toml.
- Before finishing a change: `cargo fmt`, `cargo clippy --all-targets` with no
  warnings, and `cargo test`. CI runs the same three and fails on any
  warning.
