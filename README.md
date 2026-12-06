# brx

Print the programming language breakdown of a directory.

```
$ brx
Rust         62.0%  ██████████████▉
TypeScript   30.5%  ███████▍
CSS           6.5%  █▌
Shell         1.0%  ▎
```

## What it counts

`brx` scans the current directory, or the one you name, and skips hidden
files and anything excluded by `.gitignore`. It identifies files by name,
then by extension, then by the `#!` line of extensionless scripts.

Only code is counted: programming and markup languages. Data and prose, such
as JSON or Markdown, are recognized and left out. A language's share is its
share of the physical lines in the counted files, blank lines and comments
included.

Files are identified without reading past their first line, which sets some
limits:

- Contents are not inspected, so a binary file with a code extension counts
  as code.
- File names match exactly, so `Dockerfile.dev` is not recognized, and a file
  that has an extension is never checked for a `#!` line.
- A `#!` line is not recognized when it follows a byte-order mark or sets a
  variable, as in `#!/usr/bin/env FOO=1 python3`.
- An extension that several languages share goes to one of them: `.h` to C,
  `.m` to Objective-C, `.pl` to Perl, `.fs` to F#.
- Symbolic links are not followed and not counted.

## Install

```
cargo install --path .
```

## Usage

```
brx [-l] [-f text|json] [PATH]
```

By default `brx` prints each language's share. `-l`, or `--long`, adds the
details: in text, each language's files and lines after its bar, and then
the directory's [recent activity](#activity).

```
$ brx -l
Rust         62.0%  ██████████████▉           14 files  1,240 lines
TypeScript   30.5%  ███████▍                   9 files    610 lines
CSS           6.5%  █▌                         3 files    130 lines
Shell         1.0%  ▎                          1 file      20 lines

Activity            ▂▁··▃▅▂·▁▁▂▄█▆▃▁··▂▃▁▂▅▃  88 commits in the last 24 weeks
```

On a terminal, text keeps each line within its width. When a line would
wrap, `brx` leaves out each language's files and lines, and the commit
total after the activity. If that is not enough, it narrows the bars, down
to 8 cells, and the activity with them, which then shows only the latest
days or weeks. Output to a pipe or a file is never trimmed, nor is JSON.

`-f json`, or `--format json`, prints the same breakdown as JSON:

```
$ brx -f json
{
  "languages": [
    {
      "name": "Rust",
      "percent": 75.0
    },
    {
      "name": "CSS",
      "percent": 25.0
    }
  ]
}
```

With `-l`, JSON holds every detail `brx` has: each language's kind, files,
lines and bytes, the totals, the count of unrecognized files, and the
[activity](#activity) as `activity` when there is one. Fields
added in later versions appear here too.

```
$ brx -f json -l
{
  "languages": [
    {
      "name": "Rust",
      "percent": 75.0,
      "kind": "programming",
      "files": 1,
      "lines": 3,
      "bytes": 30
    },
    {
      "name": "CSS",
      "percent": 25.0,
      "kind": "markup",
      "files": 1,
      "lines": 1,
      "bytes": 5
    }
  ],
  "total": {
    "files": 2,
    "lines": 4,
    "bytes": 35
  },
  "unrecognized_files": 1
}
```

A file or subdirectory that cannot be read, or an ignore rule that cannot be
parsed, is reported on stderr as a `brx: warning:` line. The rest is still
counted and the exit status stays 0. `brx` fails, with exit status 1, when
`PATH` is not a directory it can read or the output cannot be written.

## Activity

Inside a git repository, the details end with the commits that changed
anything under the scanned directory, counted on two scales, oldest first:
`daily_commits` for each of the last 24 days and `weekly_commits` for each
of the last 24 weeks. A day is 24 hours and a week seven days, counted back
from the moment of the scan, so the last of each always ends now.

JSON holds both scales. Text draws one, as blocks scaled to the busiest
day or week with a dot where there were no commits. It draws the days
until the commits reach back at least 12 weeks, which fills over half of
the line of weeks, and the weeks from then on, or when the days are empty.

```
Activity            ··············▃·····▁▅██  21 commits in the last 24 days
```

`brx` asks the `git` program for this. The activity is left out, without a
warning, when `git` is not installed, the directory is not in a repository
that has commits, or `git` fails to read it.

The counts have limits:

- Only the history of the checked-out branch counts, so a shallow clone
  shows less.
- A squashed branch is one commit.
- A commit dated out of order with its history can be missed.

## Try it from a checkout

```
cargo run --locked -- -f json -l src
cargo test --locked
```

## Reading the code

Follow one run from `run` in [`src/lib.rs`](src/lib.rs) into `scan` in
[`src/scan.rs`](src/scan.rs) and then `Report::new` in
[`src/report.rs`](src/report.rs). [CLAUDE.md](CLAUDE.md#layout) maps every
module and lists the conventions the code keeps.

Two places to start if you are short on time, both in `src/scan.rs`:

- `Visitor` and its `Drop`: each walker thread tallies on its own and takes
  the shared lock once, to merge when it finishes.
- `count_lines` and its test: generic over `Read`, so the test feeds it byte
  slices and the scanner feeds it files.

## License

[MIT](LICENSE).
