//! The table of known languages and the rules that map a file to one of them.

use std::path::Path;

use serde::Serialize;

use Kind::{Data, Markup, Programming, Prose};

/// Broad category of a language, using the four groups GitHub Linguist defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Source code that is compiled or interpreted.
    Programming,
    /// Languages that describe documents and their styling.
    Markup,
    /// Configuration and structured data.
    Data,
    /// Text written for people to read.
    Prose,
}

impl Kind {
    /// Kinds that count as "code": the only ones the breakdown shows.
    pub fn is_code(self) -> bool {
        matches!(self, Programming | Markup)
    }
}

/// A language and every rule that identifies its files.
#[derive(Debug)]
pub struct Language {
    /// Display name, unique among the languages brx knows.
    pub name: &'static str,
    /// Category that decides whether the breakdown shows the language.
    pub kind: Kind,
    /// Lowercase extensions without the leading dot, some compound such as `tf.json`.
    pub(crate) extensions: &'static [&'static str],
    /// Exact file names, matched before everything else.
    pub(crate) filenames: &'static [&'static str],
    /// File names that also identify the language followed by a dot and anything,
    /// as `Dockerfile` does `Dockerfile.dev`.
    pub(crate) families: &'static [&'static str],
    /// Interpreter names from a `#!` line, with any version suffix removed.
    pub(crate) interpreters: &'static [&'static str],
}

impl Language {
    /// Also identify this language by exact file names.
    const fn filenames(self, filenames: &'static [&'static str]) -> Language {
        Language { filenames, ..self }
    }

    /// Also identify this language by file-name families.
    const fn families(self, families: &'static [&'static str]) -> Language {
        Language { families, ..self }
    }

    /// Also identify this language by `#!` interpreters.
    const fn interpreters(self, interpreters: &'static [&'static str]) -> Language {
        Language {
            interpreters,
            ..self
        }
    }
}

/// Start a [`LANGUAGES`] row for a language identified by `extensions`.
const fn lang(name: &'static str, kind: Kind, extensions: &'static [&'static str]) -> Language {
    Language {
        name,
        kind,
        extensions,
        filenames: &[],
        families: &[],
        interpreters: &[],
    }
}

/// Every language `brx` recognizes, sorted by name in byte order.
pub static LANGUAGES: &[Language] = &[
    lang("AsciiDoc", Prose, &["adoc", "asciidoc"]),
    lang("Assembly", Programming, &["asm", "s", "nasm"]),
    lang("Astro", Markup, &["astro"]),
    lang("C", Programming, &["c", "h"]),
    lang("C#", Programming, &["cs", "csx"]),
    lang(
        "C++",
        Programming,
        &[
            "cpp", "cc", "cxx", "c++", "hpp", "hh", "hxx", "h++", "ipp", "tpp",
        ],
    ),
    lang("CMake", Programming, &["cmake"]).filenames(&["CMakeLists.txt"]),
    lang("CSS", Markup, &["css"]),
    lang("CSV", Data, &["csv", "tsv"]),
    lang("Clojure", Programming, &["clj", "cljs", "cljc"]),
    lang("CoffeeScript", Programming, &["coffee"]),
    lang("Crystal", Programming, &["cr"]).interpreters(&["crystal"]),
    lang("Dart", Programming, &["dart"]),
    lang("Dockerfile", Programming, &["dockerfile"])
        .filenames(&["Dockerfile", "Containerfile"])
        .families(&["Dockerfile", "Containerfile"]),
    lang("Elixir", Programming, &["ex", "exs"]).interpreters(&["elixir"]),
    lang("Elm", Programming, &["elm"]),
    lang("Emacs Lisp", Programming, &["el", "emacs", "emacs.desktop"])
        .filenames(&[
            ".abbrev_defs",
            ".emacs",
            ".emacs.desktop",
            ".gnus",
            ".spacemacs",
            ".viper",
            "Cask",
            "_emacs",
            "abbrev_defs",
        ])
        .interpreters(&["emacs"]),
    lang("Erlang", Programming, &["erl", "hrl"]).interpreters(&["escript"]),
    lang("F#", Programming, &["fs", "fsi", "fsx"]),
    lang("Fish", Programming, &["fish"]).interpreters(&["fish"]),
    lang(
        "Fortran",
        Programming,
        &["f", "f77", "f90", "f95", "f03", "f08", "for"],
    ),
    lang(
        "GLSL",
        Programming,
        &["glsl", "vert", "frag", "geom", "comp"],
    ),
    lang("Gleam", Programming, &["gleam"]),
    lang("Go", Programming, &["go"]),
    lang("GraphQL", Data, &["graphql", "gql"]),
    lang("Groovy", Programming, &["groovy", "gradle"])
        .filenames(&["Jenkinsfile"])
        .interpreters(&["groovy"]),
    lang("HCL", Programming, &["tf", "tfvars", "hcl"]).filenames(&[".terraform.lock.hcl"]),
    lang("HTML", Markup, &["html", "htm", "xhtml"]),
    lang("Haskell", Programming, &["hs", "lhs"]).interpreters(&["runhaskell"]),
    lang(
        "JSON",
        Data,
        &[
            "json",
            "jsonc",
            "json5",
            "tf.json",
            "tfvars.json",
            "tfstate",
            "tfstate.backup",
        ],
    ),
    lang("Java", Programming, &["java"]),
    lang("JavaScript", Programming, &["js", "mjs", "cjs", "jsx"]).interpreters(&["node"]),
    lang("Julia", Programming, &["jl"]).interpreters(&["julia"]),
    lang("Kotlin", Programming, &["kt", "kts"]),
    lang("Less", Markup, &["less"]),
    lang("Lua", Programming, &["lua"]).interpreters(&["lua", "luajit"]),
    lang("MATLAB", Programming, &["matlab"]),
    lang("Makefile", Programming, &["mk", "mak"])
        .filenames(&["Makefile", "makefile", "GNUmakefile"])
        .families(&["Makefile", "makefile", "GNUmakefile"])
        .interpreters(&["make"]),
    lang("Markdown", Prose, &["md", "markdown", "mdx"]),
    lang("Nim", Programming, &["nim", "nims"]),
    lang("Nix", Programming, &["nix"]),
    lang("OCaml", Programming, &["ml", "mli"]).interpreters(&["ocaml"]),
    lang("Objective-C", Programming, &["m"]),
    lang("Objective-C++", Programming, &["mm"]),
    lang("PHP", Programming, &["php", "phtml"]).interpreters(&["php"]),
    lang("Perl", Programming, &["pl", "pm"]).interpreters(&["perl"]),
    lang("PowerShell", Programming, &["ps1", "psm1", "psd1"]).interpreters(&["pwsh"]),
    lang("Prolog", Programming, &["prolog"]).interpreters(&["swipl"]),
    lang("Protocol Buffer", Data, &["proto"]),
    lang("Python", Programming, &["py", "pyi", "pyw"]).interpreters(&["python"]),
    lang("R", Programming, &["r"]).interpreters(&["Rscript"]),
    lang("Ruby", Programming, &["rb", "rake", "gemspec"])
        .filenames(&["Rakefile", "Gemfile"])
        .interpreters(&["ruby"]),
    lang("Rust", Programming, &["rs"]),
    lang("SCSS", Markup, &["scss"]),
    lang("SQL", Programming, &["sql"]),
    lang("Sass", Markup, &["sass"]),
    lang("Scala", Programming, &["scala", "sc"]).interpreters(&["scala"]),
    lang("Shell", Programming, &["sh", "bash", "zsh", "ksh"])
        .interpreters(&["sh", "bash", "zsh", "ksh", "dash", "ash"]),
    lang("Solidity", Programming, &["sol"]),
    lang("Svelte", Markup, &["svelte"]),
    lang("Swift", Programming, &["swift"]),
    lang("SystemVerilog", Programming, &["sv", "svh"]),
    lang("TOML", Data, &["toml"]).filenames(&["Cargo.lock"]),
    lang("Terraform Template", Markup, &["tftpl"]),
    lang("Text", Prose, &["txt"]),
    lang("TypeScript", Programming, &["ts", "mts", "cts", "tsx"])
        .interpreters(&["deno", "ts-node", "tsx"]),
    lang("VHDL", Programming, &["vhd", "vhdl"]),
    lang("Verilog", Programming, &["v", "vh"]),
    lang("Visual Basic", Programming, &["vb", "vbs", "bas"]),
    lang("Vue", Markup, &["vue"]),
    lang("WebAssembly", Programming, &["wat", "wast"]),
    lang("XML", Data, &["xml", "xsd", "xsl", "xslt", "svg", "plist"]),
    lang("YAML", Data, &["yml", "yaml"]),
    lang("Zig", Programming, &["zig"]),
    lang("reStructuredText", Prose, &["rst"]),
];

/// A pattern that, found on a line of a file's first bytes, points to a language.
enum Marker {
    /// The line, after leading whitespace, starts with this text.
    Starts(&'static str),
    /// The line contains this text anywhere.
    Contains(&'static str),
}

use Marker::{Contains, Starts};

impl Marker {
    /// Whether `line` shows this marker.
    fn matches(&self, line: &[u8]) -> bool {
        match self {
            Starts(text) => line.trim_ascii_start().starts_with(text.as_bytes()),
            Contains(text) => line
                .windows(text.len())
                .any(|window| window == text.as_bytes()),
        }
    }
}

/// A rule that hands a file with a shared extension to a language whose markers it shows.
struct Heuristic {
    /// The shared extension, owned in [`LANGUAGES`] by the language that keeps
    /// the file when no heuristic matches.
    extension: &'static str,
    /// Name of the language the file goes to when a marker matches.
    language: &'static str,
    /// Line patterns, any one of which decides for `language`.
    markers: &'static [Marker],
}

/// Markers that only Objective-C writes, shared by `.h` and `.m`.
const OBJECTIVE_C: &[Marker] = &[
    Starts("@interface"),
    Starts("@implementation"),
    Starts("@protocol"),
    Starts("@property"),
    Starts("@class"),
    Starts("@end"),
    Starts("#import"),
];

/// Heuristics for shared extensions, tried in order: the first that matches wins.
static HEURISTICS: &[Heuristic] = &[
    Heuristic {
        extension: "h",
        language: "Objective-C",
        markers: OBJECTIVE_C,
    },
    Heuristic {
        extension: "h",
        language: "C++",
        markers: &[
            Starts("namespace "),
            Starts("using namespace "),
            Starts("class "),
            Starts("template<"),
            Starts("template <"),
            Starts("public:"),
            Starts("protected:"),
            Starts("private:"),
            Starts("#include <iostream>"),
            Starts("#include <string>"),
            Starts("#include <vector>"),
            Starts("#include <memory>"),
            Contains("std::"),
        ],
    },
    Heuristic {
        extension: "m",
        language: "Objective-C",
        markers: OBJECTIVE_C,
    },
    Heuristic {
        extension: "m",
        language: "MATLAB",
        markers: &[Starts("%"), Starts("function "), Starts("classdef ")],
    },
    Heuristic {
        extension: "pl",
        language: "Perl",
        markers: &[
            Starts("use strict"),
            Starts("use warnings"),
            Starts("use v5"),
            Starts("use 5"),
            Starts("package "),
        ],
    },
    Heuristic {
        extension: "pl",
        language: "Prolog",
        markers: &[Starts(":-"), Contains(") :-"), Contains("):-")],
    },
];

/// Look a language up by its display name, ignoring ASCII case.
pub fn named(name: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|l| l.name.eq_ignore_ascii_case(name))
}

/// Whether the name alone gives `identify` something to go on: it matches a known
/// file name, file-name family or extension, or it has no extension and so may be a
/// `#!` script. A file for which this is false is unrecognized without being opened.
pub fn may_identify(path: &Path) -> bool {
    path.extension().is_none() || by_name(path).is_some()
}

/// Identify a file from its name and `sample`, the first bytes of its contents
/// (bounded, possibly empty, possibly cut mid-line or mid-UTF-8 sequence).
pub fn identify(path: &Path, sample: &[u8]) -> Option<&'static Language> {
    match by_name(path) {
        Some((language, Some(extension))) => Some(disambiguate(language, extension, sample)),
        Some((language, None)) => Some(language),
        None if path.extension().is_none() => by_shebang(sample),
        None => None,
    }
}

/// Identify a file from its name: exact file name, then file-name family, then
/// the longest known suffix, which is returned too when it decided.
fn by_name(path: &Path) -> Option<(&'static Language, Option<&'static str>)> {
    // Bytes rather than `str`: a name that is not valid UTF-8 can still end in `.rs`.
    let name = path.file_name()?.as_encoded_bytes();
    let exact = LANGUAGES
        .iter()
        .find(|l| l.filenames.iter().any(|f| f.as_bytes() == name));
    let family = || {
        LANGUAGES.iter().find(|l| {
            l.families.iter().any(|f| {
                name.strip_prefix(f.as_bytes())
                    .and_then(|rest| rest.strip_prefix(b"."))
                    .is_some_and(|rest| !rest.is_empty())
            })
        })
    };
    if let Some(language) = exact.or_else(family) {
        return Some((language, None));
    }
    by_suffix(name).map(|(language, extension)| (language, Some(extension)))
}

/// Find the language that claims the longest suffix after a dot in `name`,
/// ignoring ASCII case; a leading dot starts no suffix, as with [`Path::extension`].
fn by_suffix(name: &[u8]) -> Option<(&'static Language, &'static str)> {
    let name = name.to_ascii_lowercase();
    let dots = name.iter().enumerate().skip(1).filter(|&(_, &b)| b == b'.');
    dots.filter_map(|(i, _)| std::str::from_utf8(&name[i + 1..]).ok())
        .find_map(|suffix| {
            LANGUAGES.iter().find_map(|l| {
                let extension = l.extensions.iter().find(|e| **e == suffix)?;
                Some((l, *extension))
            })
        })
}

/// Hand a file whose `extension` several languages share to the first heuristic
/// its sample matches, or else to `owner`, the language that owns the extension.
fn disambiguate(owner: &'static Language, extension: &str, sample: &[u8]) -> &'static Language {
    HEURISTICS
        .iter()
        .filter(|h| h.extension == extension)
        .find(|h| {
            sample
                .split(|&b| b == b'\n')
                .any(|line| h.markers.iter().any(|m| m.matches(line)))
        })
        .and_then(|h| named(h.language))
        .unwrap_or(owner)
}

/// Identify a script from the `#!` line that starts `sample`, after any byte-order mark.
fn by_shebang(sample: &[u8]) -> Option<&'static Language> {
    let sample = sample.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(sample);
    let line = sample.split(|&b| b == b'\n').next()?;
    // Only the first line matters, and it may be cut mid-sequence: decode it lossily.
    let line = String::from_utf8_lossy(line);
    let interpreter = shebang_interpreter(&line)?;
    LANGUAGES
        .iter()
        .find(|l| l.interpreters.contains(&interpreter))
}

/// Extract the interpreter name from a `#!` line, without its path or version.
fn shebang_interpreter(first_line: &str) -> Option<&str> {
    let mut words = first_line.strip_prefix("#!")?.split_whitespace();
    let mut program = base_name(words.next()?);
    if program == "env" {
        program = base_name(env_program(words)?);
    }
    let name = program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    (!name.is_empty()).then_some(name)
}

/// The program `env` runs, past its options and `NAME=value` assignments.
fn env_program<'a>(mut words: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    while let Some(word) = words.next() {
        match word {
            // Options whose value is the next word.
            "-u" | "-C" | "-P" | "--unset" | "--chdir" => {
                words.next();
            }
            _ if word.starts_with('-') || word.contains('=') => {}
            _ => return Some(word),
        }
    }
    None
}

/// The last component of a program's path.
fn base_name(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// The name of the language `identify` finds for `path` and `sample`.
    fn identified(path: &str, sample: &[u8]) -> Option<&'static str> {
        identify(Path::new(path), sample).map(|l| l.name)
    }

    /// The name of the language a script whose contents start so is identified as.
    fn script(sample: &str) -> Option<&'static str> {
        identified("script", sample.as_bytes())
    }

    #[test]
    fn languages_are_sorted_and_unique() {
        let names: Vec<_> = LANGUAGES.iter().map(|l| l.name).collect();
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(names, sorted);
    }

    #[test]
    fn no_rule_is_claimed_twice() {
        let mut extensions = HashSet::new();
        let mut filenames = HashSet::new();
        let mut families = HashSet::new();
        let mut interpreters = HashSet::new();
        for language in LANGUAGES {
            for ext in language.extensions {
                assert_eq!(*ext, ext.to_ascii_lowercase(), "{ext} must be lowercase");
                assert!(
                    !ext.is_empty()
                        && !ext.starts_with('.')
                        && !ext.ends_with('.')
                        && !ext.contains(".."),
                    "extension {ext} must be dot-less at both ends"
                );
                assert!(extensions.insert(*ext), "extension {ext} is claimed twice");
            }
            for name in language.filenames {
                assert!(filenames.insert(*name), "file name {name} is claimed twice");
            }
            for name in language.families {
                assert!(families.insert(*name), "family {name} is claimed twice");
            }
            for name in language.interpreters {
                assert!(
                    interpreters.insert(*name),
                    "interpreter {name} is claimed twice"
                );
            }
        }
    }

    #[test]
    fn heuristics_name_known_languages_and_owned_extensions() {
        for heuristic in HEURISTICS {
            assert_eq!(
                named(heuristic.language).map(|l| l.name),
                Some(heuristic.language),
                "{} is not in LANGUAGES",
                heuristic.language
            );
            assert!(
                LANGUAGES
                    .iter()
                    .any(|l| l.extensions.contains(&heuristic.extension)),
                "no language owns .{}",
                heuristic.extension
            );
        }
    }

    #[test]
    fn detects_by_extension_case_insensitively() {
        assert_eq!(identified("src/main.rs", b""), Some("Rust"));
        assert_eq!(identified("analysis.R", b""), Some("R"));
        assert_eq!(identified("App.TSX", b""), Some("TypeScript"));
    }

    #[test]
    fn file_name_wins_over_extension() {
        assert_eq!(identified("CMakeLists.txt", b""), Some("CMake"));
        assert_eq!(identified("notes.txt", b""), Some("Text"));
        assert_eq!(identified("Dockerfile", b""), Some("Dockerfile"));
        assert_eq!(identified("Cargo.lock", b""), Some("TOML"));
    }

    #[test]
    fn families_match_a_name_followed_by_a_dot_and_anything() {
        assert_eq!(identified("Dockerfile.dev", b""), Some("Dockerfile"));
        assert_eq!(identified("Containerfile.prod", b""), Some("Dockerfile"));
        assert_eq!(identified("Makefile.debug", b""), Some("Makefile"));
        assert_eq!(identified("GNUmakefile.x", b""), Some("Makefile"));
        // A family wins over the extension that follows it.
        assert_eq!(identified("Dockerfile.json", b""), Some("Dockerfile"));
        // Nothing after the dot, or no dot at all, is not a family member.
        assert_eq!(identified("Dockerfile.", b""), None);
        assert_eq!(identified("Dockerfiles", b"#!/bin/sh"), Some("Shell"));
        // Only names listed as families extend: Gemfile does not.
        assert_eq!(identified("Gemfile.lock", b""), None);
    }

    #[test]
    fn longest_compound_suffix_wins() {
        assert_eq!(identified("main.tf", b""), Some("HCL"));
        assert_eq!(identified("prod.tfvars", b""), Some("HCL"));
        assert_eq!(identified("config.hcl", b""), Some("HCL"));
        assert_eq!(identified("main.tf.json", b""), Some("JSON"));
        assert_eq!(identified("prod.TFVARS.JSON", b""), Some("JSON"));
        assert_eq!(identified("terraform.tfstate", b""), Some("JSON"));
        assert_eq!(identified("terraform.tfstate.backup", b""), Some("JSON"));
        assert_eq!(identified(".terraform.lock.hcl", b""), Some("HCL"));
        assert_eq!(identified("user.tftpl", b""), Some("Terraform Template"));
        assert_eq!(identified("a.b.c.json", b""), Some("JSON"));
    }

    #[test]
    fn h_files_are_told_apart_by_their_contents() {
        let objc = b"#import <Foundation/Foundation.h>\n@interface Foo : NSObject\n";
        assert_eq!(identified("foo.h", objc), Some("Objective-C"));
        let cpp = b"#pragma once\nnamespace app {\nclass Widget;\n}\n";
        assert_eq!(identified("widget.h", cpp), Some("C++"));
        let std = b"void f(std::string s);\n";
        assert_eq!(identified("util.h", std), Some("C++"));
        let c = b"#ifndef UTIL_H\n#include <stdio.h>\nint add(int a, int b);\n";
        assert_eq!(identified("util.h", c), Some("C"));
        assert_eq!(identified("empty.h", b""), Some("C"));
    }

    #[test]
    fn m_files_are_told_apart_by_their_contents() {
        let objc = b"#import \"Foo.h\"\n\n@implementation Foo\n@end\n";
        assert_eq!(identified("Foo.m", objc), Some("Objective-C"));
        let matlab = b"% Compute the mean\nfunction m = average(x)\n  m = mean(x);\nend\n";
        assert_eq!(identified("average.m", matlab), Some("MATLAB"));
        assert_eq!(identified("empty.m", b""), Some("Objective-C"));
        assert_eq!(identified("script.matlab", b""), Some("MATLAB"));
        // Bytes that are not UTF-8 do not stop a marker from matching.
        assert_eq!(identified("a.m", b"%\xFF\xFE\n\xC3"), Some("MATLAB"));
    }

    #[test]
    fn pl_files_are_told_apart_by_their_contents() {
        let perl = b"use strict;\nuse warnings;\nmy $x = s/a :- b//r;\n";
        assert_eq!(identified("tool.pl", perl), Some("Perl"));
        let prolog = b":- module(family, [parent/2]).\nparent(tom, bob).\n";
        assert_eq!(identified("family.pl", prolog), Some("Prolog"));
        let clause = b"grandparent(X, Z) :- parent(X, Y), parent(Y, Z).\n";
        assert_eq!(identified("rules.pl", clause), Some("Prolog"));
        assert_eq!(identified("empty.pl", b""), Some("Perl"));
        assert_eq!(identified("plain.pl", b"print \"hi\\n\";\n"), Some("Perl"));
    }

    #[cfg(unix)]
    #[test]
    fn extension_is_detected_in_a_name_that_is_not_utf8() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let path = Path::new(OsStr::from_bytes(b"bad\xFF.rs"));
        assert_eq!(identify(path, b"").map(|l| l.name), Some("Rust"));
        assert!(may_identify(path));
        assert!(!may_identify(Path::new(OsStr::from_bytes(b"bad\xFF.png"))));
    }

    #[test]
    fn unknown_files_are_not_detected() {
        assert_eq!(identified("photo.png", b""), None);
        assert_eq!(identified("LICENSE", b""), None);
        // A file with an extension is never read as a script.
        assert_eq!(identified("photo.png", b"#!/bin/sh\n"), None);
    }

    #[test]
    fn may_identify_says_whether_the_contents_can_matter() {
        for path in [
            "main.rs",
            "main.tf.json",
            "Dockerfile.dev",
            "Cargo.lock",
            "deploy",
            ".bashrc",
            "x.h",
        ] {
            assert!(may_identify(Path::new(path)), "{path}");
        }
        for path in ["photo.png", "archive.tar.gz", "Gemfile.lock", "notes."] {
            assert!(!may_identify(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn detects_by_shebang() {
        assert_eq!(script("#!/bin/sh"), Some("Shell"));
        assert_eq!(script("#!/usr/bin/env python3\nprint()\n"), Some("Python"));
        assert_eq!(script("#!/usr/bin/python3.12 -u\r\n"), Some("Python"));
        assert_eq!(
            script("#!/usr/bin/env -S node --harmony"),
            Some("JavaScript")
        );
        assert_eq!(script("#!/usr/bin/env"), None);
        assert_eq!(script("not a shebang"), None);
        assert_eq!(script(""), None);
    }

    #[test]
    fn shebang_may_follow_a_byte_order_mark() {
        assert_eq!(script("\u{FEFF}#!/bin/bash\necho hi\n"), Some("Shell"));
        assert_eq!(script("\u{FEFF}echo hi\n"), None);
    }

    #[test]
    fn shebang_skips_env_options_and_assignments() {
        assert_eq!(script("#!/usr/bin/env FOO=1 python3"), Some("Python"));
        assert_eq!(script("#!/usr/bin/env -S VAR=x node"), Some("JavaScript"));
        assert_eq!(script("#!/usr/bin/env -i A=1 B=2 ruby -w"), Some("Ruby"));
        assert_eq!(script("#!/usr/bin/env -u HOME perl"), Some("Perl"));
        assert_eq!(script("#!/usr/bin/env FOO=1"), None);
    }

    #[test]
    fn only_the_first_line_of_a_sample_is_decoded() {
        let binary = b"#!/bin/sh\n\xFF\xFE\x00 binary";
        assert_eq!(identified("run", binary), Some("Shell"));
        let cut = b"#!/usr/bin/env python3 # caf\xC3";
        assert_eq!(identified("run", cut), Some("Python"));
    }

    #[test]
    fn new_languages_are_detected() {
        assert_eq!(identified("api.proto", b""), Some("Protocol Buffer"));
        assert_eq!(identified("add.wat", b""), Some("WebAssembly"));
        assert_eq!(identified("spec.wast", b""), Some("WebAssembly"));
        assert_eq!(identified("cpu.v", b""), Some("Verilog"));
        assert_eq!(identified("defs.vh", b""), Some("Verilog"));
        assert_eq!(identified("alu.sv", b""), Some("SystemVerilog"));
        assert_eq!(identified("pkg.svh", b""), Some("SystemVerilog"));
        assert_eq!(identified("top.vhd", b""), Some("VHDL"));
        assert_eq!(identified("top.vhdl", b""), Some("VHDL"));
        assert_eq!(identified("init.el", b""), Some("Emacs Lisp"));
        assert_eq!(identified(".emacs", b""), Some("Emacs Lisp"));
        assert_eq!(identified("_emacs", b""), Some("Emacs Lisp"));
        assert_eq!(
            script("#!/usr/bin/env -S emacs --script"),
            Some("Emacs Lisp")
        );
        assert_eq!(identified("facts.prolog", b""), Some("Prolog"));
        assert_eq!(script("#!/usr/bin/swipl"), Some("Prolog"));
        assert!(!named("Protocol Buffer").unwrap().kind.is_code());
        assert_eq!(named("Terraform Template").unwrap().kind, Markup);
    }

    #[test]
    fn named_ignores_ascii_case() {
        assert_eq!(named("rust").map(|l| l.name), Some("Rust"));
        assert_eq!(named("OBJECTIVE-C").map(|l| l.name), Some("Objective-C"));
        assert_eq!(named("emacs lisp").map(|l| l.name), Some("Emacs Lisp"));
        assert!(named("Rust ").is_none());
        assert!(named("Klingon").is_none());
    }
}
