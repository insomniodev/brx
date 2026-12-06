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
brx [-l | --json] [PATH]
```

`-l`, or `--long`, adds each language's files and lines to its line:

```
$ brx -l
Rust         62.0%  ██████████████▉           14 files  1,240 lines
TypeScript   30.5%  ███████▍                   9 files    610 lines
CSS           6.5%  █▌                         3 files    130 lines
Shell         1.0%  ▎                          1 file      20 lines
```

`--json` prints files, lines, bytes and share per language, with totals and
the count of unrecognized files:

```
$ brx --json
{
  "languages": [
    {
      "name": "Rust",
      "kind": "programming",
      "files": 1,
      "lines": 3,
      "bytes": 30,
      "percent": 75.0
    },
    {
      "name": "CSS",
      "kind": "markup",
      "files": 1,
      "lines": 1,
      "bytes": 5,
      "percent": 25.0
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

## Try it from a checkout

```
cargo run --locked -- --json src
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
