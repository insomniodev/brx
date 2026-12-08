//! Telling which files to leave out whatever their language: binary,
//! generated, vendored and documentation files, and the Linguist overrides
//! that `.gitattributes` files make.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use ignore::gitignore::{Gitignore, GitignoreBuilder};

/// Why a file was left out of the totals whatever its language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// Its content is not text.
    Binary,
    /// A tool wrote it rather than a person.
    Generated,
    /// It is a copy of someone else's code kept in the tree.
    Vendored,
    /// It is documentation, as `.gitattributes` says.
    Documentation,
}

/// What `.gitattributes` rules say about one file; `None` where no rule speaks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overrides {
    /// The language named by `linguist-language=NAME`, as written.
    pub language: Option<String>,
    /// Whether `linguist-vendored` marks the file vendored.
    pub vendored: Option<bool>,
    /// Whether `linguist-generated` marks the file generated.
    pub generated: Option<bool>,
    /// Whether `linguist-documentation` marks the file documentation.
    pub documentation: Option<bool>,
    /// Whether `linguist-detectable` makes the file count.
    pub detectable: Option<bool>,
}

/// The `.gitattributes` rules that apply under a scan root, read lazily per
/// directory and shared by the walker's threads.
pub struct Attributes {
    /// The scan root, as the walker's paths begin.
    root: PathBuf,
    /// The files of the root and the directories below it, when they do not
    /// come from the disk: by directory relative to the root.
    given: Option<HashMap<PathBuf, Given>>,
    /// Rules of the root's ancestors inside its repository, outermost first.
    ancestors: Vec<Link>,
    /// Rules of the root and the directories below it, keyed by their path
    /// relative to the root and each read at most once.
    below: RwLock<HashMap<PathBuf, Arc<OnceLock<Arc<Rules>>>>>,
    /// For each directory relative to the root, the rule sets that set
    /// anything for its files, in the order they apply.
    chains: RwLock<HashMap<PathBuf, Chain>>,
}

/// A `.gitattributes` file that does not come from the disk.
pub struct Given {
    /// What to call the file in a problem.
    pub name: PathBuf,
    /// The file's contents.
    pub text: String,
}

/// The rule sets that apply to the files of one directory, in order.
type Chain = Arc<[Link]>;

/// One rule set in a chain, with the directory its patterns are relative to.
#[derive(Clone)]
struct Link {
    /// The rules.
    rules: Arc<Rules>,
    /// Where the rules' directory lies relative to the root.
    base: Base,
}

/// Where a rule set's directory lies relative to the root.
#[derive(Clone)]
enum Base {
    /// Above the root, which lies at this path from it.
    Ancestor(PathBuf),
    /// At or below the root, at this path from it.
    Below(PathBuf),
}

impl Attributes {
    /// Prepare to look up attributes for files under `root`, reading the
    /// `.gitattributes` of its ancestors up to the nearest repository top.
    pub fn new(root: &Path) -> Attributes {
        let ancestors = repository_ancestors(root)
            .into_iter()
            .map(|(ancestor, prefix)| Link {
                rules: Arc::new(Rules::load(&ancestor.join(FILE_NAME))),
                base: Base::Ancestor(prefix),
            })
            .collect();
        Attributes {
            root: root.to_path_buf(),
            given: None,
            ancestors,
            below: RwLock::new(HashMap::new()),
            chains: RwLock::new(HashMap::new()),
        }
    }

    /// Prepare to look up attributes from files that are given rather than
    /// read from the disk: those of the root's `ancestors`, outermost first
    /// and each with the root's path relative to it, and those of the root
    /// and the directories `below` it, by directory relative to the root.
    pub fn given(ancestors: Vec<(PathBuf, Given)>, below: HashMap<PathBuf, Given>) -> Attributes {
        let ancestors = ancestors
            .into_iter()
            .map(|(prefix, file)| Link {
                rules: Arc::new(Rules::parse(&file.name, &file.text)),
                base: Base::Ancestor(prefix),
            })
            .collect();
        Attributes {
            root: PathBuf::new(),
            given: Some(below),
            ancestors,
            below: RwLock::new(HashMap::new()),
            chains: RwLock::new(HashMap::new()),
        }
    }

    /// The overrides for `path`, a file the walker found under the root
    /// (`root.join(relative)`).
    pub fn lookup(&self, path: &Path) -> Overrides {
        match path.strip_prefix(&self.root) {
            Ok(relative) => self.lookup_relative(relative),
            Err(_) => Overrides::default(),
        }
    }

    /// The overrides for the file `relative` to the root.
    pub fn lookup_relative(&self, relative: &Path) -> Overrides {
        let mut overrides = Overrides::default();
        let dir = relative.parent().unwrap_or(Path::new(""));
        let cached = {
            let chains = self.chains.read().unwrap_or_else(PoisonError::into_inner);
            chains.get(dir).map(Arc::clone)
        };
        let chain = cached.unwrap_or_else(|| self.chain(dir));
        for link in chain.iter() {
            match &link.base {
                Base::Ancestor(prefix) => link.rules.apply(&prefix.join(relative), &mut overrides),
                Base::Below(base) => {
                    if let Ok(rest) = relative.strip_prefix(base) {
                        link.rules.apply(rest, &mut overrides);
                    }
                }
            }
        }
        overrides
    }

    /// Problems met reading or parsing `.gitattributes` files, as (file,
    /// reason), sorted.
    pub fn into_problems(self) -> Vec<(PathBuf, String)> {
        let below = self
            .below
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        let ancestors = self.ancestors.iter().map(|link| &link.rules);
        let mut problems: Vec<_> = ancestors
            .chain(below.values().filter_map(|cell| cell.get()))
            .flat_map(|rules| rules.problems.iter().cloned())
            .collect();
        problems.sort();
        problems
    }

    /// Work out and cache the chain for `dir`, relative to the root, reading
    /// the rules of `dir` and the directories above it on first use.
    fn chain(&self, dir: &Path) -> Chain {
        let mut links: Vec<Link> = self
            .ancestors
            .iter()
            .filter(|link| !link.rules.lines.is_empty())
            .cloned()
            .collect();
        let mut add = |base: &Path| {
            let rules = self.rules(base);
            if !rules.lines.is_empty() {
                links.push(Link {
                    rules,
                    base: Base::Below(base.to_path_buf()),
                });
            }
        };
        let mut base = PathBuf::new();
        add(&base);
        for component in dir.components() {
            if let Component::Normal(name) = component {
                base.push(name);
                add(&base);
            }
        }
        let chain: Chain = links.into();
        let mut chains = self.chains.write().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(chains.entry(dir.to_path_buf()).or_insert(chain))
    }

    /// The rules of the directory `dir`, relative to the root, read on first use.
    fn rules(&self, dir: &Path) -> Arc<Rules> {
        let cell = {
            let cached = self.below.read().unwrap_or_else(PoisonError::into_inner);
            cached.get(dir).map(Arc::clone)
        };
        let cell = cell.unwrap_or_else(|| {
            let mut cached = self.below.write().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(cached.entry(dir.to_path_buf()).or_default())
        });
        // Read outside the map's lock; `OnceLock` makes racing threads wait
        // for one read rather than each reading the file.
        let rules = cell.get_or_init(|| {
            Arc::new(match &self.given {
                None => Rules::load(&self.root.join(dir).join(FILE_NAME)),
                // Parsed on first use, so that a file no lookup reaches
                // reports no problem, as one on the disk is never read.
                Some(given) => match given.get(dir) {
                    Some(file) => Rules::parse(&file.name, &file.text),
                    None => Rules::default(),
                },
            })
        });
        Arc::clone(rules)
    }
}

/// The name of the file holding attribute rules.
pub const FILE_NAME: &str = ".gitattributes";

/// The directories above `root` whose `.gitattributes` apply to it, outermost
/// first, each with `root`'s path relative to it; empty outside a repository.
fn repository_ancestors(root: &Path) -> Vec<(PathBuf, PathBuf)> {
    let Ok(root) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for dir in root.ancestors() {
        if dir != root
            && let Ok(prefix) = root.strip_prefix(dir)
        {
            found.push((dir.to_path_buf(), prefix.to_path_buf()));
        }
        if fs::symlink_metadata(dir.join(".git")).is_ok() {
            found.reverse();
            return found;
        }
    }
    Vec::new()
}

/// The parsed lines of one `.gitattributes` file that set Linguist attributes.
#[derive(Default)]
struct Rules {
    /// The lines, in file order.
    lines: Vec<Line>,
    /// What went wrong reading or parsing the file, as (file, reason).
    problems: Vec<(PathBuf, String)>,
}

impl Rules {
    /// Read and parse the file at `path`; a missing file has no rules.
    fn load(path: &Path) -> Rules {
        match fs::read(path) {
            Ok(bytes) => Rules::parse(path, &String::from_utf8_lossy(&bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Rules::default(),
            Err(error) => Rules {
                lines: Vec::new(),
                problems: vec![(path.to_path_buf(), error.to_string())],
            },
        }
    }

    /// Parse `text`, the contents of the file at `path`, keeping the lines
    /// that parse and noting those that do not.
    fn parse(path: &Path, text: &str) -> Rules {
        let mut rules = Rules::default();
        for (index, line) in text.lines().enumerate() {
            match Line::parse(line) {
                Ok(Some(line)) => rules.lines.push(line),
                Ok(None) => {}
                Err(reason) => rules
                    .problems
                    .push((path.to_path_buf(), format!("line {}: {reason}", index + 1))),
            }
        }
        rules
    }

    /// Apply, in order, the settings of every line whose pattern matches
    /// `relative`, a file's path relative to this file's directory.
    fn apply(&self, relative: &Path, overrides: &mut Overrides) {
        for line in &self.lines {
            if line.pattern.matched(relative, false).is_ignore() {
                for setting in &line.settings {
                    setting.apply(overrides);
                }
            }
        }
    }
}

/// One `.gitattributes` line: a pattern and the Linguist attributes it sets.
struct Line {
    /// Matches the files the line applies to.
    pattern: Gitignore,
    /// The Linguist attributes the line sets, in the order written.
    settings: Vec<Setting>,
}

impl Line {
    /// Parse one line: `None` if it sets no Linguist attribute, an error if
    /// it does but its pattern cannot be used.
    fn parse(line: &str) -> Result<Option<Line>, String> {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') || line.starts_with("[attr]") {
            return Ok(None);
        }
        let (pattern, rest) = split_pattern(line)?;
        let settings: Vec<_> = rest.split_whitespace().filter_map(Setting::parse).collect();
        if settings.is_empty() {
            return Ok(None);
        }
        if pattern.starts_with('!') {
            return Err(String::from(
                "negative patterns are ignored in git attributes",
            ));
        }
        // The root "." keeps `matched` from stripping a leading part of the
        // relative paths it is given.
        let mut builder = GitignoreBuilder::new(".");
        builder
            .add_line(None, &pattern)
            .map_err(|error| error.to_string())?;
        let pattern = builder.build().map_err(|error| error.to_string())?;
        Ok(Some(Line { pattern, settings }))
    }
}

/// Split a line into its pattern, unquoted if written in double quotes, and
/// the rest of the line.
fn split_pattern(line: &str) -> Result<(String, &str), String> {
    let Some(quoted) = line.strip_prefix('"') else {
        let end = line.find(char::is_whitespace).unwrap_or(line.len());
        return Ok((line[..end].to_string(), &line[end..]));
    };
    let mut pattern = String::new();
    let mut chars = quoted.char_indices();
    while let Some((index, c)) = chars.next() {
        match c {
            '"' => return Ok((pattern, &quoted[index + 1..])),
            '\\' => match chars.next() {
                Some((_, 't')) => pattern.push('\t'),
                Some((_, 'n')) => pattern.push('\n'),
                Some((_, other)) => pattern.push(other),
                None => break,
            },
            other => pattern.push(other),
        }
    }
    Err(String::from("unterminated quoted pattern"))
}

/// One Linguist attribute as a line sets it; `None` means unspecified.
#[derive(Debug, PartialEq, Eq)]
enum Setting {
    /// `linguist-language`.
    Language(Option<String>),
    /// `linguist-vendored`.
    Vendored(Option<bool>),
    /// `linguist-generated`.
    Generated(Option<bool>),
    /// `linguist-documentation`.
    Documentation(Option<bool>),
    /// `linguist-detectable`.
    Detectable(Option<bool>),
}

/// How a line states one attribute.
enum State<'a> {
    /// `attr`.
    Set,
    /// `-attr`.
    Unset,
    /// `!attr`.
    Unspecified,
    /// `attr=value`.
    Value(&'a str),
}

impl Setting {
    /// Parse one attribute from a line, or `None` if it is not Linguist's.
    fn parse(word: &str) -> Option<Setting> {
        let (name, state) = if let Some(name) = word.strip_prefix('-') {
            (name, State::Unset)
        } else if let Some(name) = word.strip_prefix('!') {
            (name, State::Unspecified)
        } else if let Some((name, value)) = word.split_once('=') {
            (name, State::Value(value))
        } else {
            (word, State::Set)
        };
        // As Linguist reads them: any value but `false` sets a flag.
        let flag = match state {
            State::Set => Some(true),
            State::Unset => Some(false),
            State::Unspecified => None,
            State::Value(value) => Some(value != "false"),
        };
        Some(match name {
            "linguist-language" => Setting::Language(match state {
                State::Value(value) => Some(value.to_string()),
                _ => None,
            }),
            "linguist-vendored" => Setting::Vendored(flag),
            "linguist-generated" => Setting::Generated(flag),
            "linguist-documentation" => Setting::Documentation(flag),
            "linguist-detectable" => Setting::Detectable(flag),
            _ => return None,
        })
    }

    /// Record this setting in `overrides`, replacing what an earlier rule said.
    fn apply(&self, overrides: &mut Overrides) {
        match self {
            Setting::Language(language) => overrides.language.clone_from(language),
            Setting::Vendored(flag) => overrides.vendored = *flag,
            Setting::Generated(flag) => overrides.generated = *flag,
            Setting::Documentation(flag) => overrides.documentation = *flag,
            Setting::Detectable(flag) => overrides.detectable = *flag,
        }
    }
}

/// How many leading bytes git looks at to decide whether content is binary.
const BINARY_PREFIX: usize = 8000;

/// Whether a content sample looks binary (a NUL byte, as git decides).
pub fn is_binary(sample: &[u8]) -> bool {
    sample[..sample.len().min(BINARY_PREFIX)].contains(&0)
}

/// Directory names that hold vendored code wherever they appear.
const VENDOR_DIRECTORIES: [&str; 12] = [
    "Carthage",
    "Pods",
    "Vendor",
    "bower_components",
    "jspm_packages",
    "node_modules",
    "third-party",
    "third_party",
    "thirdparty",
    "vendor",
    "vendors",
    "Vendors",
];

/// Whether a path relative to the scan root lies in a vendored location.
pub fn is_vendored(relative: &Path) -> bool {
    // Only directories count: a file named `vendor` is not vendored.
    relative
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .any(|component| match component {
            Component::Normal(name) => VENDOR_DIRECTORIES.iter().any(|dir| name == *dir),
            _ => false,
        })
}

/// File names that tools write: lock files.
const GENERATED_NAMES: [&str; 8] = [
    "Cargo.lock",
    "Gemfile.lock",
    "composer.lock",
    "go.sum",
    "package-lock.json",
    "pnpm-lock.yaml",
    "poetry.lock",
    "yarn.lock",
];

/// File name endings that tools write: minified and protobuf output.
const GENERATED_SUFFIXES: [&str; 7] = [
    ".min.js",
    ".min.css",
    ".pb.go",
    ".pb.cc",
    ".pb.h",
    "_pb2.py",
    "_pb2_grpc.py",
];

/// How many leading lines of a sample may carry a generated-file marker.
const HEADER_LINES: usize = 10;

/// Phrases, in lowercase, that declare a whole file generated.
const GENERATED_PHRASES: [&str; 7] = [
    "@generated",
    "this file is automatically generated",
    "this file was automatically generated",
    "this file is auto-generated",
    "this file was auto-generated",
    "this file is autogenerated",
    "this file was autogenerated",
];

/// Whether a path relative to the scan root, or the first lines of `sample`,
/// mark the file as generated.
pub fn is_generated(relative: &Path, sample: &[u8]) -> bool {
    generated_name(relative) || generated_header(sample)
}

/// Whether the file name is one a tool writes.
fn generated_name(relative: &Path) -> bool {
    let Some(name) = relative.file_name() else {
        return false;
    };
    let name = name.as_encoded_bytes();
    GENERATED_NAMES.iter().any(|n| name == n.as_bytes())
        || GENERATED_SUFFIXES
            .iter()
            .any(|suffix| name.len() > suffix.len() && name.ends_with(suffix.as_bytes()))
}

/// Whether the first lines of `sample` declare the file generated: a known
/// phrase, or "do not edit" on or beside a line that says "generated" (which
/// covers Go's `Code generated ... DO NOT EDIT.`).
fn generated_header(sample: &[u8]) -> bool {
    let end = sample
        .iter()
        .enumerate()
        .filter(|&(_, &b)| b == b'\n')
        .nth(HEADER_LINES - 1)
        .map_or(sample.len(), |(index, _)| index);
    // Lowercase once; bytes outside ASCII, which no marker contains, become
    // `?` so the header is text whatever the sample's encoding.
    let mut header = String::with_capacity(end);
    for &b in &sample[..end] {
        header.push(if b.is_ascii() {
            char::from(b.to_ascii_lowercase())
        } else {
            '?'
        });
    }
    // Every marker says "generat", so most files are settled here.
    if !header.contains("generat") {
        return false;
    }
    if GENERATED_PHRASES
        .iter()
        .any(|phrase| header.contains(phrase))
    {
        return true;
    }
    if !header.contains("do not edit") {
        return false;
    }
    let lines: Vec<&str> = header.split('\n').collect();
    lines.iter().enumerate().any(|(index, line)| {
        line.contains("do not edit")
            && lines[index.saturating_sub(1)..lines.len().min(index + 2)]
                .iter()
                .any(|near| near.contains("generated"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use tempfile::TempDir;

    /// A temporary directory holding `files`, given as (path, contents).
    fn fixture(files: &[(&str, &str)]) -> TempDir {
        let dir = TempDir::new().unwrap();
        for (path, contents) in files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        dir
    }

    /// The overrides for `relative` under `root`, with a fresh [`Attributes`].
    fn lookup(root: &Path, relative: &str) -> Overrides {
        Attributes::new(root).lookup(&root.join(relative))
    }

    #[test]
    fn attributes_are_shared_between_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Attributes>();
    }

    #[test]
    fn binary_is_a_nul_byte_in_the_first_8000_bytes() {
        assert!(is_binary(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"));
        assert!(!is_binary(b"fn main() {}\n"));
        assert!(!is_binary(b""));
        assert!(!is_binary("caf\u{e9} \u{1f600}".as_bytes()));
        assert!(!is_binary(b"\xff\xfe not utf-8 but no nul"));
        let mut late = vec![b'a'; BINARY_PREFIX];
        late.push(0);
        assert!(!is_binary(&late));
        late[BINARY_PREFIX - 1] = 0;
        assert!(is_binary(&late));
    }

    #[test]
    fn vendored_directories_anywhere_in_the_path() {
        for path in [
            "node_modules/left-pad/index.js",
            "web/node_modules/a.js",
            "vendor/github.com/x/y.go",
            "Vendor/a.c",
            "lib/vendors/a.js",
            "third_party/zlib/zlib.h",
            "third-party/a.c",
            "thirdparty/a.c",
            "ios/Pods/AFNetworking/a.m",
            "Carthage/Checkouts/a.swift",
            "bower_components/jquery/jquery.js",
            "jspm_packages/a.js",
        ] {
            assert!(is_vendored(Path::new(path)), "{path}");
        }
        for path in [
            "src/vendor.rs",
            "vendor",
            "vendored/a.c",
            "src/my_vendor/a.c",
            "VENDOR/a.c",
            "src/third_party_notes.md",
            "a.rs",
        ] {
            assert!(!is_vendored(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn generated_by_name() {
        for path in [
            "dist/app.min.js",
            "css/site.min.css",
            "api/v1/user.pb.go",
            "proto/user.pb.cc",
            "proto/user.pb.h",
            "user_pb2.py",
            "user_pb2_grpc.py",
            "Cargo.lock",
            "web/package-lock.json",
            "yarn.lock",
            "pnpm-lock.yaml",
            "Gemfile.lock",
            "poetry.lock",
            "composer.lock",
            "go.sum",
        ] {
            assert!(is_generated(Path::new(path), b""), "{path}");
        }
        for path in [
            "app.js",
            "min.js",
            ".min.js",
            "admin.js",
            "user.pb",
            "pb2.py",
            "Cargo.toml",
            "lock.rs",
            "go.mod",
            "package.json",
        ] {
            assert!(!is_generated(Path::new(path), b""), "{path}");
        }
    }

    #[test]
    fn generated_by_header() {
        let path = Path::new("a.txt");
        for header in [
            "// Code generated by protoc-gen-go. DO NOT EDIT.\npackage x\n",
            "// Code generated by mockgen; DO NOT EDIT.\n",
            "# @generated by buck\n",
            "/*\n * @generated SignedSource<<abc>>\n */\n",
            "// AUTOGENERATED FILE - DO NOT EDIT\n",
            "# This file is generated by a tool.\n# DO NOT EDIT\n",
            "# DO NOT EDIT\n# auto-generated by bindgen\n",
            "/* This file is automatically generated by cbindgen. */\n",
            "# This file was autogenerated by some hot garbage.\n",
            "// This file is auto-generated.\n",
            "#!/bin/sh\n# This file was automatically generated by configure.\n",
        ] {
            assert!(is_generated(path, header.as_bytes()), "{header:?}");
        }
    }

    #[test]
    fn ordinary_headers_are_not_generated() {
        let path = Path::new("a.txt");
        let late = format!("{}// Code generated by x. DO NOT EDIT.\n", "\n".repeat(20));
        for header in [
            "// Copyright 2024 The Authors. All rights reserved.\n\
             // Use of this source code is governed by a BSD-style license.\n",
            "Permission is hereby granted, free of charge, to any person obtaining a copy\n\
             of this software and associated documentation files (the \"Software\"), to deal\n\
             THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND\n",
            "// Licensed under the Apache License, Version 2.0 (the \"License\");\n\
             // you may not use this file except in compliance with the License.\n",
            "// Do not edit this function without updating the tests.\n",
            "# Generated code lives in build/, not here.\n",
            "# DO NOT EDIT\n\n\n# the generated table below is checked by hand\n",
            "// Code generated by x. DO NOT ED",
            &late,
        ] {
            assert!(!is_generated(path, header.as_bytes()), "{header:?}");
        }
        // Not UTF-8, cut short, and a marker split across the cut.
        assert!(!is_generated(path, b"\xff\xfe\x00// DO NOT EDIT\n\xc3"));
        assert!(is_generated(path, b"\xff\xfe// @generated\n\xc3"));
    }

    #[test]
    fn every_attribute_form() {
        let dir = fixture(&[(
            ".gitattributes",
            "# a comment\n\
             \n\
             a.x linguist-vendored linguist-generated=true linguist-documentation=false\n\
             b.x -linguist-vendored linguist-detectable linguist-language=Objective-C++\n\
             c.x text eol=lf -diff\n\
             d.x linguist-generated=yes linguist-language\n\
             [attr]vendor linguist-vendored\n\
             e.x vendor\n",
        )]);
        assert_eq!(
            lookup(dir.path(), "a.x"),
            Overrides {
                vendored: Some(true),
                generated: Some(true),
                documentation: Some(false),
                ..Overrides::default()
            }
        );
        assert_eq!(
            lookup(dir.path(), "b.x"),
            Overrides {
                language: Some(String::from("Objective-C++")),
                vendored: Some(false),
                detectable: Some(true),
                ..Overrides::default()
            }
        );
        assert_eq!(lookup(dir.path(), "c.x"), Overrides::default());
        assert_eq!(
            lookup(dir.path(), "d.x"),
            Overrides {
                generated: Some(true),
                ..Overrides::default()
            }
        );
        // Macros are not expanded.
        assert_eq!(lookup(dir.path(), "e.x"), Overrides::default());
        assert!(Attributes::new(dir.path()).into_problems().is_empty());
    }

    #[test]
    fn patterns_follow_gitattributes_syntax() {
        let dir = fixture(&[
            (
                ".gitattributes",
                "*.gen linguist-generated\n\
                 /top.x linguist-vendored\n\
                 docs/** linguist-documentation\n\
                 build/ linguist-generated\n\
                 lib/*.c linguist-language=C++\n\
                 \"with space.x\" linguist-vendored\n",
            ),
            ("sub/.gitattributes", "*.y linguist-detectable=false\n"),
        ]);
        let root = dir.path();
        let attributes = Attributes::new(root);
        let at = |relative: &str| attributes.lookup(&root.join(relative));
        assert_eq!(at("a/b/c.gen").generated, Some(true));
        assert_eq!(at("top.x").vendored, Some(true));
        assert_eq!(at("sub/top.x").vendored, None);
        assert_eq!(at("docs/a/b.md").documentation, Some(true));
        assert_eq!(at("x/docs/a.md").documentation, None);
        // A trailing slash matches only directories, never the files in them.
        assert_eq!(at("build/a.rs").generated, None);
        assert_eq!(at("lib/a.c").language.as_deref(), Some("C++"));
        assert_eq!(at("lib/sub/a.c").language, None);
        assert_eq!(at("with space.x").vendored, Some(true));
        // A deeper file's patterns are relative to its own directory.
        assert_eq!(at("sub/deep/a.y").detectable, Some(false));
        assert_eq!(at("a.y").detectable, None);
    }

    #[test]
    fn later_lines_win_per_attribute() {
        let dir = fixture(&[(
            ".gitattributes",
            "*.x linguist-vendored linguist-generated\n\
             a.x -linguist-vendored\n\
             b.x !linguist-generated\n",
        )]);
        assert_eq!(
            lookup(dir.path(), "a.x"),
            Overrides {
                vendored: Some(false),
                generated: Some(true),
                ..Overrides::default()
            }
        );
        assert_eq!(
            lookup(dir.path(), "b.x"),
            Overrides {
                vendored: Some(true),
                generated: None,
                ..Overrides::default()
            }
        );
    }

    #[test]
    fn deeper_files_win() {
        let dir = fixture(&[
            (
                ".gitattributes",
                "*.x linguist-vendored linguist-generated linguist-language=Rust\n\
                 *.z linguist-documentation=false\n",
            ),
            (
                "sub/.gitattributes",
                "*.x linguist-vendored=false !linguist-language\n",
            ),
            ("sub/deeper/.gitattributes", "*.z linguist-documentation\n"),
        ]);
        let root = dir.path();
        assert_eq!(
            lookup(root, "sub/a.x"),
            Overrides {
                vendored: Some(false),
                generated: Some(true),
                ..Overrides::default()
            }
        );
        assert_eq!(lookup(root, "a.x").language.as_deref(), Some("Rust"));
        assert_eq!(lookup(root, "sub/deeper/a.z").documentation, Some(true));
        assert_eq!(lookup(root, "sub/a.z").documentation, Some(false));
    }

    #[test]
    fn ancestors_apply_up_to_the_repository_top() {
        let dir = fixture(&[
            (".gitattributes", "*.x linguist-documentation\n"),
            ("repo/.git/HEAD", "ref: refs/heads/main\n"),
            (
                "repo/.gitattributes",
                "*.x linguist-vendored\nsub/a.x linguist-language=C\n",
            ),
            ("repo/sub/.gitattributes", "*.x linguist-generated\n"),
            ("repo/sub/root/.gitattributes", "*.x -linguist-generated\n"),
        ]);
        let root = dir.path().join("repo/sub/root");
        assert_eq!(
            lookup(&root, "a.x"),
            Overrides {
                vendored: Some(true),
                generated: Some(false),
                ..Overrides::default()
            }
        );
        // An ancestor's anchored pattern sees the path from its own directory.
        let sub = dir.path().join("repo/sub");
        assert_eq!(lookup(&sub, "a.x").language.as_deref(), Some("C"));
        // A repository top that is the root itself has no ancestors.
        let top = dir.path().join("repo");
        assert_eq!(lookup(&top, "a.x").documentation, None);
    }

    #[test]
    fn given_files_apply_as_those_on_the_disk_do() {
        let given = |name: &str, text: &str| Given {
            name: PathBuf::from(name),
            text: text.to_owned(),
        };
        let ancestors = vec![
            (
                PathBuf::from("sub/root"),
                given(
                    "r:.gitattributes",
                    "*.x linguist-vendored\nsub/root/a.x linguist-language=C\n",
                ),
            ),
            (
                PathBuf::from("root"),
                given(
                    "r:sub/.gitattributes",
                    "*.x linguist-generated\n{a linguist-vendored\n",
                ),
            ),
        ];
        let below = HashMap::from([
            (
                PathBuf::new(),
                given("r:sub/root/.gitattributes", "*.x -linguist-generated\n"),
            ),
            (
                PathBuf::from("deep"),
                given(
                    "r:sub/root/deep/.gitattributes",
                    "*.x linguist-documentation\n",
                ),
            ),
            (
                PathBuf::from("unused"),
                given("r:sub/root/unused/.gitattributes", "{b linguist-vendored\n"),
            ),
        ]);
        let attributes = Attributes::given(ancestors, below);
        assert_eq!(
            attributes.lookup_relative(Path::new("a.x")),
            Overrides {
                language: Some(String::from("C")),
                vendored: Some(true),
                generated: Some(false),
                ..Overrides::default()
            }
        );
        let deep = attributes.lookup_relative(Path::new("deep/er/b.x"));
        assert_eq!(deep.documentation, Some(true));
        assert_eq!(deep.language, None);
        // Only the files a lookup reached are parsed, and so report problems.
        let problems = attributes.into_problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].0, PathBuf::from("r:sub/.gitattributes"));
        assert!(problems[0].1.starts_with("line 2: "), "{problems:?}");
    }

    #[test]
    fn no_ancestors_outside_a_repository() {
        let dir = fixture(&[
            (".gitattributes", "*.x linguist-vendored\n"),
            ("root/.gitattributes", "*.x linguist-generated\n"),
        ]);
        let canonical = fs::canonicalize(dir.path()).unwrap();
        if canonical.ancestors().any(|d| d.join(".git").exists()) {
            eprintln!("skipped: the temporary directory is inside a repository");
            return;
        }
        assert_eq!(
            lookup(&dir.path().join("root"), "a.x"),
            Overrides {
                generated: Some(true),
                ..Overrides::default()
            }
        );
    }

    #[test]
    fn unparsable_patterns_are_reported_and_the_rest_apply() {
        let dir = fixture(&[
            (
                "sub/.gitattributes",
                "{a linguist-vendored\n\
                 *.rs linguist-generated\n\
                 !*.rs linguist-vendored\n\
                 \"open linguist-vendored\n\
                 {b text\n",
            ),
            ("sub/a.rs", ""),
        ]);
        let root = dir.path();
        let attributes = Attributes::new(root);
        for _ in 0..3 {
            assert_eq!(
                attributes.lookup(&root.join("sub/a.rs")),
                Overrides {
                    generated: Some(true),
                    ..Overrides::default()
                }
            );
        }
        let problems = attributes.into_problems();
        let file = root.join("sub/.gitattributes");
        let lines: Vec<_> = problems
            .iter()
            .map(|(path, reason)| {
                assert_eq!(path, &file);
                reason.split(':').next().unwrap()
            })
            .collect();
        // The bad pattern on a line setting nothing of Linguist's is not read.
        assert_eq!(lines, ["line 1", "line 3", "line 4"], "{problems:?}");
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_file_is_reported_once() {
        use std::os::unix::fs::PermissionsExt;

        let dir = fixture(&[
            (".gitattributes", "*.x linguist-vendored\n"),
            ("sub/.gitattributes", "*.x linguist-generated\n"),
        ]);
        let root = dir.path();
        let file = root.join("sub/.gitattributes");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&file).is_ok() {
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
            eprintln!("skipped: this user can read files regardless of their mode");
            return;
        }
        let attributes = Attributes::new(root);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for name in ["sub/a.x", "sub/b.x", "sub/c/d.x"] {
                        assert_eq!(
                            attributes.lookup(&root.join(name)),
                            Overrides {
                                vendored: Some(true),
                                ..Overrides::default()
                            }
                        );
                    }
                });
            }
        });
        let problems = attributes.into_problems();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].0, file);
    }

    #[test]
    fn paths_outside_the_root_have_no_overrides() {
        let dir = fixture(&[(".gitattributes", "*.x linguist-vendored\n")]);
        let attributes = Attributes::new(&dir.path().join("sub"));
        assert_eq!(
            attributes.lookup(&dir.path().join("a.x")),
            Overrides::default()
        );
    }
}
