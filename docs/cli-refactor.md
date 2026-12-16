# brx subcommands and library refactor

Proposed implementation plan for [PR #1](https://github.com/insomniodev/brx/pull/1).
The baseline is `main` at `c24b510`. The feature branch is
`workspace-overview` at `ad2122a`. Treat the version bumps on that branch
separately from the feature work.

Keep `brx` useful as a single command that answers “What languages are
here?” without starting Git. Give workspace inspection, comparison and
trends their own commands, help and validation. Keep one Cargo package,
one library and one binary.

## Command contract

| Invocation | Result | Options specific to the operation |
| --- | --- | --- |
| `brx [PATH]` | Language or directory breakdown | `--depth N`, `--group-by directory`, `--projects`, `--git`, `--activity` |
| `brx repos [PATH]` | Recursive workspace overview | `--sort path\|total\|last-commit`, `--since YYYY-MM-DD` |
| `brx compare REF [PATH]` | Changes from one commit to the working tree | `--depth N`, `--group-by directory` |
| `brx trend REF REF... [-- PATH]` | Totals at two or more commits in argument order, followed by the working tree | None |

```sh
brx
brx src --depth 2 --git
brx repos ~/code --sort total --since 2026-01-01
brx compare HEAD~10 src -l
brx trend v0.1.0 v0.2.0 HEAD -- src
```

- Default every path to `.`. A trend treats every positional argument
  before `--` as a revision. Never probe the filesystem to guess whether
  an argument is a revision or a directory.
- Exact command names win in the first position. Scan a directory called
  `repos` with `brx ./repos` or `brx -- repos`. Cover all three reserved
  names and keep `brx help` available as a path by disabling Clap's
  automatic help subcommand.
- Share `-l/--long`, `-f/--format`, `--unit`, `--hidden`, `--no-ignore`,
  `--include`, `--exclude`, `--language`, `--all-languages` and `--strict`.
  Accept shared options before or after the command. Keep repeatable
  filters in order, including when supplied on both sides.
- Reject unused options at parse time with exit 2. For example,
  `brx trend A B --depth 2` and `brx repos --git` must fail before any
  scan. Keep root help short and put mode-specific examples in each
  command's help.

### Compatibility

Keep the existing `--repos [PATH]` spelling as a hidden alias for one
release. Route it through the same handler as `repos`. Explain in release
notes that recursive discovery includes the root, nested working trees
get their own rows and text gains a total. The alias preserves syntax,
so scripts relying on immediate children or counting text rows need a
migration note. Keep stderr clean for scripts and strict mode.

The reviewed `main` has no `--compare`. Introduce the two history commands
directly. Check published tags before release and add a temporary adapter
only if users already received the flag. Preserve schema 1 field names,
types and report identifiers. Test compact and detailed JSON separately.

## Code layout

```text
src/
  main.rs              process I/O, terminal width, broken pipes, exit codes
  lib.rs               public re-exports and module declarations
  lib/
    mod.rs             analysis entry points and root validation
    scan.rs            filesystem walk, measurement and counts
    classify.rs        file classification and attributes
    language.rs        language registry and detection
    project/           manifest inspection
    git/               isolated read-only Git commands and tree access
    workspace.rs       discovery and per-repository scans
    snapshot.rs        historical file selection and measurement
    compare.rs         file pairing and raw changes
  cli/                 Clap definitions, parsers and compatibility mapping
  run/                 dispatch, one handler per operation, warning policy
  report/              ranking, report models, text and JSON renderers
  error.rs             existing public error type
```

Keep Cargo's standard crate root. Declare the private analysis module
once in `src/lib.rs` with `#[path = "lib/mod.rs"] mod analysis;`. Use
ordinary child modules under it. This avoids a second crate and keeps
`brx::analyze` and the other public names at the crate root. Keep
analysis independent of Clap, terminal width, formatting and process I/O.
Move shared measurement types out of the parser where needed. Keep
report models private and preserve writer injection in `brx::run`.

Use a private Clap parser with an optional subcommand and typed arguments
for each operation. Normalize it into one operation per invocation. Keep
the existing public `Args` construction pattern, `Args::parse_from` and
`run(&args, width, out, warn)` working through a compatibility adapter.
Test the documented Rust example as an external crate consumer. Check
exhaustive struct literals and enum matches explicitly and document any
source breaks before choosing a release version.

Each handler builds a report and its warnings. One shared output path
prints warnings, renders the chosen view, flushes the writer and applies
`--strict` after successful output. Keep exit 1 for operational failures,
2 for usage errors and 3 for a completed report with strict warnings.

## Delivery sequence

Use the existing PR as the source of the feature commits. Split the work
into reviewable changes and keep each intermediate branch buildable.

### 1. Capture behavior and introduce the command structure

- [ ] Record text, JSON, stderr and exit status for the current default
  scan, directory grouping, optional sections and `--repos`. Include an
  empty directory, an unreadable entry, a narrow terminal and a broken pipe.
- [ ] On `main`, add `repos` with today's overview behavior and the hidden
  alias. Keep common arguments global, scope the other options to their
  commands and test the path collisions above. Add each history command
  with its implementation so no placeholder command ships.
- [ ] Move existing analysis files and their unit tests in a mechanical
  commit. Extract dispatch and rendering separately. Compare output with
  the fixtures before introducing new report semantics.

### 2. Port history and fix snapshot mismatches

Adapt `d6f06b2` and `35ac8bb` to the new layout. Land `compare` first,
then `trend` in a separate commit. Resolve all requested refs before the
first scan. Retain exact-content rename pairing and defer fuzzy renames,
patches and other Git diff features.

- [ ] **Nested working trees.** Record the directories skipped by the
  current walk, including vendored repositories omitted from workspace
  rows. Apply these boundaries to every comparison snapshot before loading
  rules or blobs. Continue skipping Git tree entries of mode `160000`.
  Commit `lib/file.rs`, run `git init lib` and verify a clean comparison
  with HEAD and a flat trend. Test a genuine submodule conversion separately
  so historical boundaries cannot hide ordinary files at other revisions.
- [ ] **Partial clones.** Index rule paths and blob IDs first. Read ignore
  rules only for visited directories when enabled and load attributes only
  for selected files and their ancestors. In a `blob:none` fixture,
  `brx compare HEAD~1 --no-ignore --exclude ignored --strict` must exit 0
  when only unused rules are missing. A required missing blob must warn
  and exit 3. Assert the clone gains no objects in either case.
- [ ] **Detectability.** Preserve content equality separately from a
  change in classification. Apply language coverage before assigning
  status. A detectability-only change to `a.rs` under `--language Rust`
  must leave the changed-file list empty. The default view should still
  report a removal if the file leaves coverage. Test equal-size edits too.
- [ ] Run the same fixture through disk and commit scans with hidden
  files, nested ignores, overrides, globs and a subdirectory root. Compare
  selected paths, counts and skipped categories. Keep the working tree
  and index unchanged and block lazy fetching across Git versions.

### 3. Port recursive workspaces and fix date filtering

Adapt `4a7c0c2` after the shared scan changes. Keep the root row, nested
ownership, linked worktrees, vendored exclusions and weighted totals.
Apply sorting and date filtering only to `repos`.

- [ ] Replace `last_commit(...).ok()` with explicit handling. An unborn
  branch has no date and stays quiet. If Git fails when filtering, warn,
  exclude the undatable row and mark the aggregate partial. Keep other
  rows. With date sorting alone, retain the row with an unknown date,
  sort it last and warn. Report missing Git once per run.
- [ ] Test unavailable Git, a single failing repository, no commits,
  inclusive UTC cutoffs, tied dates, and all rows excluded. Verify the
  difference between a valid empty result and an incomplete one in text,
  JSON and exit status. Under `--strict`, write the report before exit 3.
- [ ] Verify every file contributes once. Recompute shares and totals
  from listed repositories and check the legacy spelling gives the same
  report as the new command.

### 4. Verify and release

- [ ] Update README usage, migration examples, Rust examples and the
  module map in CLAUDE.md. Keep the version change in a separate commit.
- [ ] Run the checks below after each change. Exercise the existing CI
  matrix on Linux, macOS, Windows and the minimum Rust version, 1.88.
- [ ] Compare release builds against `c24b510` for default scans and
  `ad2122a` for history and recursive workspaces. Measure elapsed time
  and peak memory on a small tree, a large monorepo and a nested workspace.
  Record fixture revisions, thread count, cold and warm runs, and Git
  invocations. Verify bare `brx` still starts no Git subprocess.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo doc --locked --no-deps
```

Hold further feature additions until the migration examples, regression
fixtures and benchmark results are reviewed.
