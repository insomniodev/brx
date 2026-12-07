//! Recognizing the projects in a directory from their manifests, without
//! running anything they name.

mod cargo;
mod docker;
mod go;
mod license;
mod maven;
mod npm;
mod python;
mod terraform;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

/// The most of a file detection reads: enough for any sane manifest.
const READ_LIMIT: u64 = 1024 * 1024;

/// The ecosystems brx recognizes a project by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Ecosystem {
    /// A Rust package or workspace, from `Cargo.toml`.
    Cargo,
    /// A Go module, from `go.mod`.
    Go,
    /// A JavaScript or TypeScript package, from `package.json`.
    Npm,
    /// A Python project, from `pyproject.toml` or the files before it.
    Python,
    /// Container images, from a `Dockerfile` or a Compose file.
    Docker,
    /// A Terraform configuration, from its `.tf` files.
    Terraform,
    /// A Maven project, from `pom.xml`.
    Maven,
}

impl Ecosystem {
    /// The ecosystem's name as people write it.
    pub fn name(self) -> &'static str {
        match self {
            Ecosystem::Cargo => "Cargo",
            Ecosystem::Go => "Go",
            Ecosystem::Npm => "npm",
            Ecosystem::Python => "Python",
            Ecosystem::Docker => "Docker",
            Ecosystem::Terraform => "Terraform",
            Ecosystem::Maven => "Maven",
        }
    }
}

/// One thing known about a project, with the file that shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    /// What is known, as the file writes it or as brx names it.
    pub value: String,
    /// The file that shows it, relative to the scan root, `/`-separated.
    pub evidence: String,
}

impl Fact {
    /// The fact `value`, shown by the file `evidence`.
    fn new(value: impl Into<String>, evidence: &str) -> Fact {
        Fact {
            value: value.into(),
            evidence: evidence.to_owned(),
        }
    }
}

/// A project found from its manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// Its directory relative to the root, `/`-separated, `.` for the root.
    pub path: String,
    /// The ecosystem its manifest belongs to.
    pub ecosystem: Ecosystem,
    /// The file that identifies it, relative to the root, `/`-separated.
    pub manifest: String,
    /// The tool that builds it or manages its dependencies.
    pub build_tool: Fact,
    /// Its name, when the manifest gives one.
    pub name: Option<Fact>,
    /// The framework it is built on, when a known one is a dependency.
    pub framework: Option<Fact>,
    /// Its license, as the manifest declares it or a license file shows it.
    pub license: Option<Fact>,
}

impl Project {
    /// A project of `ecosystem` in `dir`, identified by the file `manifest`
    /// there and built by `build_tool`, with nothing else known yet.
    fn new(
        tree: &Tree,
        dir: &Path,
        ecosystem: Ecosystem,
        manifest: &str,
        build_tool: Fact,
    ) -> Project {
        Project {
            path: slash(dir),
            ecosystem,
            manifest: tree.evidence(dir, manifest),
            build_tool,
            name: None,
            framework: None,
            license: None,
        }
    }
}

/// Whether a file with this name may be evidence of a project: a manifest,
/// a lock file, a Terraform file or a license file.
pub fn is_project_file(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    cargo::is_project_file(name)
        || go::is_project_file(name)
        || npm::is_project_file(name)
        || python::is_project_file(name)
        || docker::is_project_file(name)
        || terraform::is_project_file(name)
        || maven::is_project_file(name)
        || license::is_license_file(name)
}

/// The projects shown by `files`, paths relative to `root` as
/// `Scan::project_files` holds them, sorted by path, then ecosystem. Files
/// are read and parsed, never run; one that cannot be read or parsed
/// contributes only its presence.
pub fn detect(root: &Path, files: &[PathBuf]) -> Vec<Project> {
    let tree = Tree::new(root, files);
    let detectors: [fn(&Tree, &Path) -> Option<Project>; 7] = [
        cargo::detect,
        go::detect,
        npm::detect,
        python::detect,
        docker::detect,
        terraform::detect,
        maven::detect,
    ];
    let mut projects = Vec::new();
    for dir in tree.dirs.keys() {
        for detector in detectors {
            if let Some(mut project) = detector(&tree, dir) {
                if project.license.is_none() {
                    project.license = license::from_files(&tree, dir);
                }
                projects.push(project);
            }
        }
    }
    projects.sort_by(|a, b| (&a.path, a.ecosystem).cmp(&(&b.path, b.ecosystem)));
    projects
}

/// The project files a detection can see, by directory.
struct Tree<'a> {
    /// The directory the paths are relative to.
    root: &'a Path,
    /// The names of the project files in each directory, relative to `root`.
    dirs: BTreeMap<PathBuf, BTreeSet<String>>,
}

impl<'a> Tree<'a> {
    /// Index `files`, relative to `root`, by directory, leaving out those in
    /// Terraform's `.terraform` cache of downloaded modules.
    fn new(root: &'a Path, files: &[PathBuf]) -> Tree<'a> {
        let mut dirs: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
        for file in files {
            let file: PathBuf = file
                .components()
                .filter(|c| matches!(c, Component::Normal(_)))
                .collect();
            if file.components().any(|c| c.as_os_str() == ".terraform") {
                continue;
            }
            let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
                continue;
            };
            if let Some(name) = name.to_str() {
                let names = dirs.entry(dir.to_path_buf()).or_default();
                names.insert(name.to_owned());
            }
        }
        Tree { root, dirs }
    }

    /// Whether `dir` holds a project file called `name`.
    fn has(&self, dir: &Path, name: &str) -> bool {
        self.dirs.get(dir).is_some_and(|names| names.contains(name))
    }

    /// The names of the project files in `dir`, in byte order.
    fn names(&self, dir: &Path) -> impl Iterator<Item = &str> {
        self.dirs.get(dir).into_iter().flatten().map(String::as_str)
    }

    /// The first of `names` that `dir` holds.
    fn first_of<'n>(&self, dir: &Path, names: &[&'n str]) -> Option<&'n str> {
        names.iter().copied().find(|name| self.has(dir, name))
    }

    /// The path of `name` in `dir` as evidence: relative to the root and
    /// `/`-separated.
    fn evidence(&self, dir: &Path, name: &str) -> String {
        slash(&dir.join(name))
    }

    /// The text of the project file `name` in `dir`, or `None` when there
    /// is none or it cannot be read.
    fn read(&self, dir: &Path, name: &str) -> Option<String> {
        if !self.has(dir, name) {
            return None;
        }
        read(&self.root.join(dir).join(name))
    }

    /// The license the file at `path`, written relative to `dir` as a
    /// manifest names it, shows by its text, when it stays inside the root
    /// and its text is one brx knows.
    fn license_file(&self, dir: &Path, path: &str) -> Option<Fact> {
        let relative = inside(&dir.join(path))?;
        let text = read(&self.root.join(&relative))?;
        let license = license::identify(&text)?;
        Some(Fact::new(license, &slash(&relative)))
    }
}

/// `path` with its `.` and `..` resolved, or `None` when it is absolute or
/// leaves the directory it is relative to.
fn inside(path: &Path) -> Option<PathBuf> {
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => resolved.push(name),
            Component::CurDir => {}
            Component::ParentDir => {
                if !resolved.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(resolved)
}

/// Up to [`READ_LIMIT`] bytes of the file at `path` as text, or `None`
/// when it cannot be read.
fn read(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    let file = File::open(path).ok()?;
    file.take(READ_LIMIT).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// `relative` written with `/` between its components, or `.` when empty.
fn slash(relative: &Path) -> String {
    let parts: Vec<_> = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        String::from(".")
    } else {
        parts.join("/")
    }
}

/// The display name of the first of `frameworks`, in their order of
/// preference, that `depends` says is a dependency.
fn framework(
    frameworks: &[(&str, &'static str)],
    depends: impl Fn(&str) -> bool,
) -> Option<&'static str> {
    frameworks
        .iter()
        .find(|(dependency, _)| depends(dependency))
        .map(|(_, name)| *name)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    /// Write `files` (path, contents) under a fresh temporary directory.
    pub(super) fn fixture(files: &[(&str, &str)]) -> TempDir {
        let dir = TempDir::new().unwrap();
        for (path, contents) in files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        dir
    }

    /// Detect the projects among the project files of `files`, as a scan
    /// would collect them, leaving out what a scan finds vendored.
    pub(super) fn projects(files: &[(&str, &str)]) -> Vec<Project> {
        let dir = fixture(files);
        let found: Vec<_> = files
            .iter()
            .map(|(path, _)| PathBuf::from(path))
            .filter(|path| is_project_file(path.file_name().unwrap()))
            .filter(|path| !crate::classify::is_vendored(path))
            .collect();
        detect(dir.path(), &found)
    }

    /// The value and evidence of `fact`, for comparing.
    pub(super) fn pair(fact: &Option<Fact>) -> Option<(&str, &str)> {
        fact.as_ref()
            .map(|fact| (fact.value.as_str(), fact.evidence.as_str()))
    }

    const MIT: &str = "MIT License\n\nCopyright (c) 2026 Someone\n\n\
        Permission is hereby granted, free of charge, to any person obtaining a copy\n\
        of this software and associated documentation files (the \"Software\"), to deal\n\
        in the Software without restriction...\n\n\
        The above copyright notice and this permission notice shall be included in all\n\
        copies or substantial portions of the Software.\n";

    #[test]
    fn finds_each_project_of_a_nested_tree_with_its_evidence() {
        let projects = projects(&[
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"crates/*\"]\n\n\
                 [workspace.package]\nlicense = \"MIT OR Apache-2.0\"\n",
            ),
            (
                "crates/api/Cargo.toml",
                "[package]\nname = \"api\"\nlicense.workspace = true\n\n\
                 [dependencies]\naxum = \"0.8\"\n",
            ),
            ("LICENSE", MIT),
            (
                "web/package.json",
                r#"{"name": "site", "dependencies": {"next": "15", "react": "19"}}"#,
            ),
            ("web/pnpm-lock.yaml", "lockfileVersion: '9.0'\n"),
            ("infra/variables.tf", "variable \"region\" {}\n"),
            ("infra/main.tf", "terraform {}\n"),
            ("Dockerfile", "FROM scratch\n"),
            ("compose.yaml", "name: stack\nservices: {}\n"),
            (
                "svc/go.mod",
                "module example.com/svc\n\ngo 1.23\n\nrequire (\n\
                 \tgithub.com/gin-gonic/gin v1.10.0 // indirect\n)\n",
            ),
            (
                "py/pyproject.toml",
                "[tool.poetry]\nname = \"tool\"\nlicense = \"BSD-3-Clause\"\n\n\
                 [tool.poetry.dependencies]\npython = \"^3.12\"\nDjango = \"^5\"\n\n\
                 [build-system]\nbuild-backend = \"poetry.core.masonry.api\"\n",
            ),
            (
                "java/pom.xml",
                "<?xml version=\"1.0\"?>\n<project>\n  <!-- <artifactId>no</artifactId> -->\n\
                 <parent>\n    <groupId>org.springframework.boot</groupId>\n\
                 <artifactId>spring-boot-starter-parent</artifactId>\n  </parent>\n\
                 <artifactId>shop</artifactId>\n  <licenses><license>\
                 <name>Apache-2.0</name></license></licenses>\n</project>\n",
            ),
            ("node_modules/x/package.json", r#"{"name": "x"}"#),
        ]);

        type Row<'p> = (
            &'p str,
            Ecosystem,
            &'p str,
            (&'p str, &'p str),
            Option<(&'p str, &'p str)>,
            Option<(&'p str, &'p str)>,
            Option<(&'p str, &'p str)>,
        );
        let rows: Vec<Row> = projects
            .iter()
            .map(|p| {
                let tool = (p.build_tool.value.as_str(), p.build_tool.evidence.as_str());
                let (name, framework, license) =
                    (pair(&p.name), pair(&p.framework), pair(&p.license));
                (
                    p.path.as_str(),
                    p.ecosystem,
                    p.manifest.as_str(),
                    tool,
                    name,
                    framework,
                    license,
                )
            })
            .collect();
        let mit = Some(("MIT", "LICENSE"));
        assert_eq!(
            rows,
            [
                (
                    ".",
                    Ecosystem::Cargo,
                    "Cargo.toml",
                    ("Cargo", "Cargo.toml"),
                    None,
                    None,
                    Some(("MIT OR Apache-2.0", "Cargo.toml")),
                ),
                (
                    ".",
                    Ecosystem::Docker,
                    "compose.yaml",
                    ("Docker Compose", "compose.yaml"),
                    Some(("stack", "compose.yaml")),
                    None,
                    mit,
                ),
                (
                    "crates/api",
                    Ecosystem::Cargo,
                    "crates/api/Cargo.toml",
                    ("Cargo", "crates/api/Cargo.toml"),
                    Some(("api", "crates/api/Cargo.toml")),
                    Some(("Axum", "crates/api/Cargo.toml")),
                    Some(("MIT OR Apache-2.0", "Cargo.toml")),
                ),
                (
                    "infra",
                    Ecosystem::Terraform,
                    "infra/main.tf",
                    ("Terraform", "infra/main.tf"),
                    None,
                    None,
                    mit,
                ),
                (
                    "java",
                    Ecosystem::Maven,
                    "java/pom.xml",
                    ("Maven", "java/pom.xml"),
                    Some(("shop", "java/pom.xml")),
                    Some(("Spring Boot", "java/pom.xml")),
                    Some(("Apache-2.0", "java/pom.xml")),
                ),
                (
                    "py",
                    Ecosystem::Python,
                    "py/pyproject.toml",
                    ("Poetry", "py/pyproject.toml"),
                    Some(("tool", "py/pyproject.toml")),
                    Some(("Django", "py/pyproject.toml")),
                    Some(("BSD-3-Clause", "py/pyproject.toml")),
                ),
                (
                    "svc",
                    Ecosystem::Go,
                    "svc/go.mod",
                    ("Go", "svc/go.mod"),
                    Some(("example.com/svc", "svc/go.mod")),
                    Some(("Gin", "svc/go.mod")),
                    mit,
                ),
                (
                    "web",
                    Ecosystem::Npm,
                    "web/package.json",
                    ("pnpm", "web/pnpm-lock.yaml"),
                    Some(("site", "web/package.json")),
                    Some(("Next.js", "web/package.json")),
                    mit,
                ),
            ]
        );
    }

    #[test]
    fn an_unreadable_or_unparsable_manifest_still_shows_its_project() {
        let projects = projects(&[
            ("Cargo.toml", "[package\nname = "),
            ("package.json", "{ not json"),
            ("pom.xml", "<project><artifactId>"),
        ]);
        let found: Vec<_> = projects
            .iter()
            .map(|p| (p.ecosystem, p.build_tool.value.as_str(), p.name.is_none()))
            .collect();
        assert_eq!(
            found,
            [
                (Ecosystem::Cargo, "Cargo", true),
                (Ecosystem::Npm, "npm", true),
                (Ecosystem::Maven, "Maven", true),
            ]
        );
        let missing = detect(Path::new("/nonexistent"), &[PathBuf::from("go.mod")]);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].name, None);
    }

    #[test]
    fn terraform_caches_are_not_projects() {
        let projects = projects(&[(".terraform/modules/x/main.tf", "")]);
        assert!(projects.is_empty(), "{projects:?}");
    }

    #[test]
    fn recognizes_project_file_names() {
        for name in [
            "Cargo.toml",
            "go.mod",
            "package.json",
            "yarn.lock",
            "pyproject.toml",
            "requirements.txt",
            "Dockerfile",
            "Dockerfile.dev",
            "api.Dockerfile",
            "compose.yml",
            "main.tf",
            "main.tf.json",
            "pom.xml",
            "LICENSE",
            "LICENSE-MIT",
            "COPYING.LESSER",
        ] {
            assert!(is_project_file(OsStr::new(name)), "{name}");
        }
        for name in ["main.rs", "cargo.toml", "license.rs", "tfvars", "README.md"] {
            assert!(!is_project_file(OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn paths_resolve_only_inside_the_root() {
        assert_eq!(inside(Path::new("a/./b/../c")), Some(PathBuf::from("a/c")));
        assert_eq!(inside(Path::new("a/../../c")), None);
        assert_eq!(inside(Path::new("/etc/passwd")), None);
        assert_eq!(slash(Path::new("")), ".");
        assert_eq!(slash(Path::new("a/b")), "a/b");
    }
}
