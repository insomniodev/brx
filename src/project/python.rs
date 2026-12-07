//! Python projects, from `pyproject.toml` and the files that came before it.

use std::collections::BTreeMap;
use std::path::Path;

use toml::{Table, Value};

use super::{Ecosystem, Fact, Project, Tree};

/// Files that make a directory a Python project, the strongest first: the
/// first present is the manifest.
const MANIFESTS: [&str; 5] = [
    "pyproject.toml",
    "setup.cfg",
    "setup.py",
    "Pipfile",
    "requirements.txt",
];

/// Lock files, in order of preference, and the tool each shows.
const LOCK_FILES: [(&str, &str); 4] = [
    ("poetry.lock", "Poetry"),
    ("uv.lock", "uv"),
    ("pdm.lock", "PDM"),
    ("Pipfile.lock", "Pipenv"),
];

/// Build backends, by the start of their module path, and the tool each is.
const BACKENDS: [(&str, &str); 12] = [
    ("poetry.core", "Poetry"),
    ("poetry.masonry", "Poetry"),
    ("hatchling", "Hatch"),
    ("setuptools", "setuptools"),
    ("flit_core", "Flit"),
    ("flit", "Flit"),
    ("pdm.backend", "PDM"),
    ("pdm.pep517", "PDM"),
    ("maturin", "Maturin"),
    ("uv_build", "uv"),
    ("scikit_build_core", "scikit-build-core"),
    ("mesonpy", "meson-python"),
];

/// `[tool.*]` tables of `pyproject.toml` that show the tool managing it.
const TOOL_TABLES: [(&str, &str); 4] = [
    ("poetry", "Poetry"),
    ("uv", "uv"),
    ("pdm", "PDM"),
    ("hatch", "Hatch"),
];

/// Files that show a tool when nothing more telling does, in order.
const FALLBACKS: [(&str, &str); 5] = [
    ("Pipfile", "Pipenv"),
    ("setup.cfg", "setuptools"),
    ("setup.py", "setuptools"),
    // Without a `[build-system]`, PEP 517 tools build with setuptools.
    ("pyproject.toml", "setuptools"),
    ("requirements.txt", "pip"),
];

/// Frameworks a dependency shows, most telling first, by normalized name.
const FRAMEWORKS: [(&str, &str); 8] = [
    ("django", "Django"),
    ("fastapi", "FastAPI"),
    ("flask", "Flask"),
    ("litestar", "Litestar"),
    ("starlette", "Starlette"),
    ("tornado", "Tornado"),
    ("aiohttp", "aiohttp"),
    ("streamlit", "Streamlit"),
];

/// Whether a file with this name is Python evidence.
pub fn is_project_file(name: &str) -> bool {
    MANIFESTS.contains(&name) || LOCK_FILES.iter().any(|(lock, _)| *lock == name)
}

/// The Python project in `dir`, if it has one of the [`MANIFESTS`].
pub fn detect(tree: &Tree, dir: &Path) -> Option<Project> {
    let manifest = tree.first_of(dir, &MANIFESTS)?;
    let pyproject = toml(tree, dir, "pyproject.toml");
    let pyproject_path = tree.evidence(dir, "pyproject.toml");
    let setup_cfg = tree.read(dir, "setup.cfg").map(|text| metadata(&text));

    let tool = build_tool(tree, dir, pyproject.as_ref());
    let mut project = Project::new(tree, dir, Ecosystem::Python, manifest, tool);

    let project_table = pyproject.as_ref().and_then(|t| t.get("project"));
    let poetry = pyproject
        .as_ref()
        .and_then(|t| t.get("tool"))
        .and_then(|tool| tool.get("poetry"));
    let text = |table: Option<&Value>, key: &str| {
        let value = table.and_then(|table| table.get(key));
        value.and_then(Value::as_str).map(str::to_owned)
    };
    let cfg = |key: &str| {
        let value = setup_cfg.as_ref().and_then(|metadata| metadata.get(key));
        value.map(|value| Fact::new(value.as_str(), &tree.evidence(dir, "setup.cfg")))
    };

    project.name = text(project_table, "name")
        .or_else(|| text(poetry, "name"))
        .map(|name| Fact::new(name, &pyproject_path))
        .or_else(|| cfg("name"));

    let declared = project_table.and_then(|table| table.get("license"));
    project.license = match declared {
        Some(Value::String(license)) => Some(Fact::new(license, &pyproject_path)),
        Some(Value::Table(license)) => {
            if let Some(file) = license.get("file").and_then(Value::as_str) {
                tree.license_file(dir, file)
            } else {
                let text = license.get("text").and_then(Value::as_str);
                text.and_then(|text| license_text(text, &pyproject_path))
            }
        }
        _ => None,
    }
    .or_else(|| text(poetry, "license").map(|l| Fact::new(l, &pyproject_path)))
    .or_else(|| cfg("license"));

    project.framework = framework(tree, dir, pyproject.as_ref());
    Some(project)
}

/// The tool that manages the project in `dir`, whose `pyproject.toml`, if
/// any, is `pyproject`: by lock file, then build backend, then `[tool.*]`
/// table, then the files present.
fn build_tool(tree: &Tree, dir: &Path, pyproject: Option<&Table>) -> Fact {
    if let Some((lock, tool)) = LOCK_FILES.iter().find(|(lock, _)| tree.has(dir, lock)) {
        return Fact::new(*tool, &tree.evidence(dir, lock));
    }
    let evidence = tree.evidence(dir, "pyproject.toml");
    if let Some(pyproject) = pyproject {
        let backend = pyproject
            .get("build-system")
            .and_then(|system| system.get("build-backend"))
            .and_then(Value::as_str);
        if let Some(backend) = backend {
            let known = BACKENDS.iter().find(|(module, _)| {
                let rest = backend.strip_prefix(module);
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            });
            return Fact::new(known.map_or(backend, |(_, tool)| *tool), &evidence);
        }
        let tables = pyproject.get("tool").and_then(Value::as_table);
        let table = TOOL_TABLES
            .iter()
            .find(|(key, _)| tables.is_some_and(|tables| tables.contains_key(*key)));
        if let Some((_, tool)) = table {
            return Fact::new(*tool, &evidence);
        }
    }
    let (file, tool) = FALLBACKS
        .iter()
        .find(|(file, _)| tree.has(dir, file))
        .expect("a Python project has one of its manifests");
    Fact::new(*tool, &tree.evidence(dir, file))
}

/// The framework the dependencies of the project in `dir` show, from its
/// `pyproject.toml`, then its `Pipfile`, then its `requirements.txt`.
fn framework(tree: &Tree, dir: &Path, pyproject: Option<&Table>) -> Option<Fact> {
    let mut sources: Vec<(Vec<String>, String)> = Vec::new();
    if let Some(pyproject) = pyproject {
        let mut names = Vec::new();
        let listed = pyproject
            .get("project")
            .and_then(|project| project.get("dependencies"))
            .and_then(Value::as_array);
        for requirement in listed.into_iter().flatten().filter_map(Value::as_str) {
            names.extend(requirement_name(requirement));
        }
        let poetry = pyproject
            .get("tool")
            .and_then(|tool| tool.get("poetry"))
            .and_then(|poetry| poetry.get("dependencies"))
            .and_then(Value::as_table);
        names.extend(
            poetry
                .into_iter()
                .flat_map(|t| t.keys().map(|k| normalize(k))),
        );
        sources.push((names, tree.evidence(dir, "pyproject.toml")));
    }
    if let Some(pipfile) = toml(tree, dir, "Pipfile") {
        let packages = pipfile.get("packages").and_then(Value::as_table);
        let names = packages
            .into_iter()
            .flat_map(|t| t.keys().map(|k| normalize(k)));
        sources.push((names.collect(), tree.evidence(dir, "Pipfile")));
    }
    if let Some(text) = tree.read(dir, "requirements.txt") {
        let names = text.lines().filter_map(requirement_name).collect();
        sources.push((names, tree.evidence(dir, "requirements.txt")));
    }
    let depends = |name: &str| {
        sources
            .iter()
            .any(|(names, _)| names.iter().any(|n| n == name))
    };
    let framework = super::framework(&FRAMEWORKS, depends)?;
    let (dependency, _) = FRAMEWORKS.iter().find(|(_, f)| *f == framework)?;
    let (_, evidence) = sources
        .iter()
        .find(|(names, _)| names.iter().any(|n| n == dependency))?;
    Some(Fact::new(framework, evidence))
}

/// The license whose text a manifest holds: its identifier when brx knows
/// the text, else the text itself when it is short enough to be a name.
fn license_text(text: &str, evidence: &str) -> Option<Fact> {
    if let Some(license) = super::license::identify(text) {
        return Some(Fact::new(license, evidence));
    }
    let text = text.trim();
    (!text.is_empty() && !text.contains('\n') && text.len() <= 64)
        .then(|| Fact::new(text, evidence))
}

/// The normalized name of the package a requirement line asks for, unless
/// the line is blank, a comment or an option.
fn requirement_name(line: &str) -> Option<String> {
    let line = line.trim_start();
    if line.starts_with('-') {
        return None;
    }
    let end = line
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
        .unwrap_or(line.len());
    let name = &line[..end];
    (!name.is_empty()).then(|| normalize(name))
}

/// A package name as PEP 503 compares it: lowercase, with runs of `-`,
/// `_` and `.` as one `-`.
fn normalize(name: &str) -> String {
    let mut normal = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            if !normal.ends_with('-') {
                normal.push('-');
            }
        } else {
            normal.extend(c.to_lowercase());
        }
    }
    normal
}

/// The keys and values of the `[metadata]` section of a `setup.cfg`.
fn metadata(text: &str) -> BTreeMap<String, String> {
    let mut metadata = BTreeMap::new();
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed == "[metadata]";
            continue;
        }
        // Continuation lines are indented; comments start with `#` or `;`.
        if !inside || line.starts_with(char::is_whitespace) || trimmed.starts_with(['#', ';']) {
            continue;
        }
        if let Some((key, value)) = trimmed.split_once(['=', ':']) {
            let (key, value) = (key.trim(), value.trim());
            if !value.is_empty() && !value.starts_with("file:") && !value.starts_with("attr:") {
                metadata.insert(key.to_owned(), value.to_owned());
            }
        }
    }
    metadata
}

/// The TOML file `name` in `dir`, parsed, when it is there and parses.
fn toml(tree: &Tree, dir: &Path, name: &str) -> Option<Table> {
    tree.read(dir, name)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{pair, projects};
    use super::*;

    #[test]
    fn the_strongest_file_is_the_manifest_and_a_lock_file_names_the_tool() {
        let found = projects(&[
            (
                "a/pyproject.toml",
                "[project]\nname = \"a\"\nlicense = { text = \"MIT\" }\n\
                 dependencies = [\"FastAPI>=0.110\", \"uvicorn[standard]\"]\n\n\
                 [build-system]\nbuild-backend = \"hatchling.build\"\n",
            ),
            ("a/uv.lock", ""),
            ("a/requirements.txt", "Django==5\n"),
            ("b/setup.py", "raise SystemExit('never run')\n"),
            (
                "b/setup.cfg",
                "[metadata]\nname = bee\nlicense = Apache-2.0\n[options]\nname = no\n",
            ),
            (
                "c/requirements.txt",
                "# web\n-r base.txt\nflask_cors\nFlask>=3\n",
            ),
            ("d/pyproject.toml", "[project]\nname = \"d\"\n"),
            (
                "e/pyproject.toml",
                "[build-system]\nbuild-backend = \"pdm.backend\"\n",
            ),
            ("e/Pipfile", "[packages]\nstreamlit = \"*\"\n"),
        ]);
        let rows: Vec<_> = found
            .iter()
            .map(|p| {
                (
                    p.manifest.as_str(),
                    (p.build_tool.value.as_str(), p.build_tool.evidence.as_str()),
                    pair(&p.name),
                    pair(&p.framework),
                    pair(&p.license),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (
                    "a/pyproject.toml",
                    ("uv", "a/uv.lock"),
                    Some(("a", "a/pyproject.toml")),
                    // The most telling framework wins, wherever it is listed.
                    Some(("Django", "a/requirements.txt")),
                    Some(("MIT", "a/pyproject.toml")),
                ),
                (
                    "b/setup.cfg",
                    ("setuptools", "b/setup.cfg"),
                    Some(("bee", "b/setup.cfg")),
                    None,
                    Some(("Apache-2.0", "b/setup.cfg")),
                ),
                (
                    "c/requirements.txt",
                    ("pip", "c/requirements.txt"),
                    None,
                    Some(("Flask", "c/requirements.txt")),
                    None,
                ),
                (
                    "d/pyproject.toml",
                    ("setuptools", "d/pyproject.toml"),
                    Some(("d", "d/pyproject.toml")),
                    None,
                    None,
                ),
                (
                    "e/pyproject.toml",
                    ("PDM", "e/pyproject.toml"),
                    None,
                    Some(("Streamlit", "e/Pipfile")),
                    None,
                ),
            ]
        );
    }

    #[test]
    fn requirement_names_are_normalized() {
        assert_eq!(
            requirement_name("Django_Rest.Framework>=3"),
            Some("django-rest-framework".into())
        );
        assert_eq!(requirement_name("  # comment"), None);
        assert_eq!(requirement_name("--index-url x"), None);
        assert_eq!(requirement_name(""), None);
    }
}
