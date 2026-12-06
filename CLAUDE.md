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
- `src/lib.rs` has `run`, which wires the modules together. It writes only to
  the `out` and `warn` writers it is given, never to stdout/stderr directly.
  The modules are private: the public API is `run`, `Args`, `Format` and
  `Error`.
- `src/cli.rs` defines the clap `Args` and the output `Format`.
- `src/language.rs` holds the `LANGUAGES` table and detection
  (`from_path`, `from_shebang`).
- `src/scan.rs` walks the tree in parallel and returns raw `Scan` totals.
  It neither filters by kind nor ranks languages: that is reporting.
- `src/activity.rs` asks the `git` program for the directory's recent
  commits and returns them as an `Activity`, or `None` in the cases the
  [README](README.md#activity) lists. `run` fetches it only for a detailed
  report and puts it in the `Summary`.
- `src/report.rs` turns a `Scan` into a ranked `Report` and renders it
  (`write_text`, `write_json`). All wording of the breakdown lives here.
- `src/error.rs` is the single `Error` enum for failures that stop a run.
  Its `Display` leaves the cause to `source`; `main` prints both.
  A problem that only leaves something out of the totals (an unreadable file
  or subdirectory, an ignore rule that does not parse) is not an error: it
  goes in `Scan::warnings` and prints as a warning, best-effort.

## Conventions

- Adding a language is one `lang(...)` entry in `LANGUAGES`, kept in byte
  order by name, with `.filenames(...)` and `.interpreters(...)` when it has
  them. Extensions are lowercase and without the dot. Unit tests
  reject unsorted names and any extension, file name or interpreter claimed
  twice.
- Renderers take `&Report` and `&mut impl Write` and return `io::Result`.
  They print what the report holds and take no options of their own,
  except the line width `write_text` fits its text to, as the
  [README](README.md#usage) describes.
- A report holds each language's name and share; everything else is detail,
  kept only with `-l`. A new field goes in `RowDetail` (per language) or
  `Summary` (whole scan), which JSON then writes on its own. Text shows a
  chosen few details, so a new one appears there only if `write_text`
  learns it. A field goes in `Row` itself only if it is part of the ranking.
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
  and skip when `repository` finds no git.
- Before finishing a change: `cargo fmt`, `cargo clippy --all-targets` with no
  warnings, and `cargo test`. CI runs the same three and fails on any
  warning.
