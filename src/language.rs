//! The table of known languages and the rules that map a file to one of them.

use std::ffi::OsStr;
use std::path::Path;

use serde::Serialize;

use Kind::{Data, Markup, Programming, Prose};

/// Broad category of a language, using the four groups GitHub Linguist defines.
#[derive(Debug, Clone, Copy, Serialize)]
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
    /// Display name, unique in [`LANGUAGES`].
    pub name: &'static str,
    /// Category that decides whether the breakdown shows the language.
    pub kind: Kind,
    /// Lowercase extensions, without the leading dot.
    pub extensions: &'static [&'static str],
    /// Exact file names, matched before extensions.
    pub filenames: &'static [&'static str],
    /// Interpreter names from a `#!` line, with any version suffix removed.
    pub interpreters: &'static [&'static str],
}

impl Language {
    /// Also identify this language by exact file names.
    const fn filenames(self, filenames: &'static [&'static str]) -> Language {
        Language { filenames, ..self }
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
    lang("Dockerfile", Programming, &["dockerfile"]).filenames(&["Dockerfile", "Containerfile"]),
    lang("Elixir", Programming, &["ex", "exs"]).interpreters(&["elixir"]),
    lang("Elm", Programming, &["elm"]),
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
    lang("HCL", Programming, &["tf", "tfvars", "hcl"]),
    lang("HTML", Markup, &["html", "htm", "xhtml"]),
    lang("Haskell", Programming, &["hs", "lhs"]).interpreters(&["runhaskell"]),
    lang("JSON", Data, &["json", "jsonc", "json5"]),
    lang("Java", Programming, &["java"]),
    lang("JavaScript", Programming, &["js", "mjs", "cjs", "jsx"]).interpreters(&["node"]),
    lang("Julia", Programming, &["jl"]).interpreters(&["julia"]),
    lang("Kotlin", Programming, &["kt", "kts"]),
    lang("Less", Markup, &["less"]),
    lang("Lua", Programming, &["lua"]).interpreters(&["lua", "luajit"]),
    lang("Makefile", Programming, &["mk", "mak"])
        .filenames(&["Makefile", "makefile", "GNUmakefile"])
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
    lang("TOML", Data, &["toml"]).filenames(&["Cargo.lock"]),
    lang("Text", Prose, &["txt"]),
    lang("TypeScript", Programming, &["ts", "mts", "cts", "tsx"])
        .interpreters(&["deno", "ts-node", "tsx"]),
    lang("Visual Basic", Programming, &["vb", "vbs", "bas"]),
    lang("Vue", Markup, &["vue"]),
    lang("XML", Data, &["xml", "xsd", "xsl", "xslt", "svg", "plist"]),
    lang("YAML", Data, &["yml", "yaml"]),
    lang("Zig", Programming, &["zig"]),
    lang("reStructuredText", Prose, &["rst"]),
];

/// Identify a file from its name alone: exact file name first, then extension.
pub fn from_path(path: &Path) -> Option<&'static Language> {
    by_file_name(path).or_else(|| by_extension(path))
}

/// Find the language that claims this exact file name.
fn by_file_name(path: &Path) -> Option<&'static Language> {
    let file_name = path.file_name()?.to_str()?;
    LANGUAGES.iter().find(|l| l.filenames.contains(&file_name))
}

/// Find the language that claims this extension, whatever the rest of the
/// name holds: a name that is not valid UTF-8 can still end in `.rs`.
fn by_extension(path: &Path) -> Option<&'static Language> {
    let extension = path
        .extension()
        .and_then(OsStr::to_str)?
        .to_ascii_lowercase();
    LANGUAGES
        .iter()
        .find(|l| l.extensions.contains(&extension.as_str()))
}

/// Identify a script from its `#!` line, e.g. `#!/usr/bin/env python3`.
pub fn from_shebang(first_line: &str) -> Option<&'static Language> {
    let interpreter = shebang_interpreter(first_line)?;
    LANGUAGES
        .iter()
        .find(|l| l.interpreters.contains(&interpreter))
}

/// Extract the interpreter name from a `#!` line, without its path or version.
fn shebang_interpreter(first_line: &str) -> Option<&str> {
    let mut words = first_line.strip_prefix("#!")?.split_whitespace();
    let mut program = base_name(words.next()?);
    if program == "env" {
        // Skip env's own options, such as `-S`, to reach the real program.
        program = base_name(words.find(|w| !w.starts_with('-'))?);
    }
    let name = program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    (!name.is_empty()).then_some(name)
}

/// The last component of a program's path.
fn base_name(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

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
        let mut interpreters = HashSet::new();
        for language in LANGUAGES {
            for ext in language.extensions {
                assert_eq!(*ext, ext.to_ascii_lowercase(), "{ext} must be lowercase");
                assert!(extensions.insert(*ext), "extension {ext} is claimed twice");
            }
            for name in language.filenames {
                assert!(filenames.insert(*name), "file name {name} is claimed twice");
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
    fn detects_by_extension_case_insensitively() {
        assert_eq!(from_path(Path::new("src/main.rs")).unwrap().name, "Rust");
        assert_eq!(from_path(Path::new("analysis.R")).unwrap().name, "R");
        assert_eq!(from_path(Path::new("App.TSX")).unwrap().name, "TypeScript");
    }

    #[test]
    fn file_name_wins_over_extension() {
        assert_eq!(
            from_path(Path::new("CMakeLists.txt")).unwrap().name,
            "CMake"
        );
        assert_eq!(from_path(Path::new("notes.txt")).unwrap().name, "Text");
        assert_eq!(
            from_path(Path::new("Dockerfile")).unwrap().name,
            "Dockerfile"
        );
    }

    #[cfg(unix)]
    #[test]
    fn extension_is_detected_in_a_name_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;

        let path = Path::new(OsStr::from_bytes(b"bad\xFF.rs"));
        assert_eq!(from_path(path).unwrap().name, "Rust");
    }

    #[test]
    fn unknown_files_are_not_detected() {
        assert!(from_path(Path::new("photo.png")).is_none());
        assert!(from_path(Path::new("LICENSE")).is_none());
    }

    #[test]
    fn detects_by_shebang() {
        assert_eq!(from_shebang("#!/bin/sh").unwrap().name, "Shell");
        assert_eq!(
            from_shebang("#!/usr/bin/env python3").unwrap().name,
            "Python"
        );
        assert_eq!(
            from_shebang("#!/usr/bin/python3.12 -u").unwrap().name,
            "Python"
        );
        assert_eq!(
            from_shebang("#!/usr/bin/env -S node --harmony")
                .unwrap()
                .name,
            "JavaScript"
        );
        assert!(from_shebang("#!/usr/bin/env").is_none());
        assert!(from_shebang("not a shebang").is_none());
    }
}
