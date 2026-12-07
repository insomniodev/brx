//! Rust packages and workspaces, from `Cargo.toml`.

use std::path::Path;

use toml::{Table, Value};

use super::{Ecosystem, Fact, Project, Tree};

/// The manifest's name.
const MANIFEST: &str = "Cargo.toml";

/// Frameworks a dependency shows, most telling first.
const FRAMEWORKS: [(&str, &str); 11] = [
    ("tauri", "Tauri"),
    ("leptos", "Leptos"),
    ("dioxus", "Dioxus"),
    ("yew", "Yew"),
    ("bevy", "Bevy"),
    ("axum", "Axum"),
    ("actix-web", "Actix Web"),
    ("rocket", "Rocket"),
    ("warp", "Warp"),
    ("poem", "Poem"),
    ("tide", "Tide"),
];

/// Whether a file with this name is Cargo evidence.
pub fn is_project_file(name: &str) -> bool {
    name == MANIFEST
}

/// The Cargo project in `dir`, if it has a `Cargo.toml`.
pub fn detect(tree: &Tree, dir: &Path) -> Option<Project> {
    if !tree.has(dir, MANIFEST) {
        return None;
    }
    let manifest = tree.evidence(dir, MANIFEST);
    let tool = Fact::new("Cargo", &manifest);
    let mut project = Project::new(tree, dir, Ecosystem::Cargo, MANIFEST, tool);
    let Some(table) = parse(tree, dir) else {
        return Some(project);
    };
    if let Some(package) = table.get("package").and_then(Value::as_table) {
        let name = package.get("name").and_then(Value::as_str);
        project.name = name.map(|name| Fact::new(name, &manifest));
        project.license = license(tree, dir, package);
    } else if let Some(workspace) = table.get("workspace") {
        // A virtual workspace declares the license its members inherit.
        let package = workspace.get("package");
        let license = package.and_then(|package| package.get("license"));
        let license = license.and_then(Value::as_str);
        project.license = license.map(|license| Fact::new(license, &manifest));
    }
    let dependencies = table.get("dependencies").and_then(Value::as_table);
    let depends = |crate_name: &str| {
        dependencies.is_some_and(|dependencies| {
            dependencies.iter().any(|(key, value)| {
                // A renamed dependency names its crate as `package`.
                let package = value.get("package").and_then(Value::as_str);
                package.unwrap_or(key) == crate_name
            })
        })
    };
    let framework = super::framework(&FRAMEWORKS, depends);
    project.framework = framework.map(|framework| Fact::new(framework, &manifest));
    Some(project)
}

/// The license `package`, in `dir`'s manifest, declares: its `license`, or
/// the license its `license-file` holds, either of them possibly inherited
/// from the workspace.
fn license(tree: &Tree, dir: &Path, package: &Table) -> Option<Fact> {
    let manifest = tree.evidence(dir, MANIFEST);
    match package.get("license") {
        Some(Value::String(license)) => return Some(Fact::new(license, &manifest)),
        Some(value) if inherited(value) => {
            let (root, workspace) = workspace_package(tree, dir)?;
            let license = workspace.get("license").and_then(Value::as_str)?;
            return Some(Fact::new(license, &tree.evidence(root, MANIFEST)));
        }
        _ => {}
    }
    match package.get("license-file") {
        Some(Value::String(file)) => tree.license_file(dir, file),
        Some(value) if inherited(value) => {
            let (root, workspace) = workspace_package(tree, dir)?;
            let file = workspace.get("license-file").and_then(Value::as_str)?;
            tree.license_file(root, file)
        }
        _ => None,
    }
}

/// Whether a manifest value is `{ workspace = true }`.
fn inherited(value: &Value) -> bool {
    value.get("workspace").and_then(Value::as_bool) == Some(true)
}

/// The directory of the workspace root `dir`'s package belongs to, the
/// nearest of `dir` and the directories above it whose manifest has a
/// `[workspace]`, and that workspace's `[workspace.package]`.
fn workspace_package<'d>(tree: &Tree, dir: &'d Path) -> Option<(&'d Path, Table)> {
    let mut manifests = dir.ancestors().filter(|dir| tree.has(dir, MANIFEST));
    let (root, workspace) = manifests.find_map(|dir| {
        let mut table = parse(tree, dir)?;
        let workspace = table.remove("workspace")?;
        Some((dir, workspace))
    })?;
    match workspace {
        Value::Table(mut workspace) => match workspace.remove("package") {
            Some(Value::Table(package)) => Some((root, package)),
            _ => None,
        },
        _ => None,
    }
}

/// The manifest in `dir`, parsed, or `None` when it cannot be read or parsed.
fn parse(tree: &Tree, dir: &Path) -> Option<Table> {
    tree.read(dir, MANIFEST)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{pair, projects};

    #[test]
    fn reads_name_license_and_framework_from_the_manifest() {
        let found = projects(&[(
            "Cargo.toml",
            "[package]\nname = \"app\"\nlicense = \"MIT\"\n\n\
             [dependencies]\nweb = { package = \"actix-web\", version = \"4\" }\n\
             [dev-dependencies]\naxum = \"0.8\"\n",
        )]);
        assert_eq!(pair(&found[0].name), Some(("app", "Cargo.toml")));
        assert_eq!(pair(&found[0].license), Some(("MIT", "Cargo.toml")));
        assert_eq!(pair(&found[0].framework), Some(("Actix Web", "Cargo.toml")));
    }

    #[test]
    fn reads_a_license_file_the_manifest_names_or_inherits() {
        let mit = "Permission is hereby granted, free of charge, to any person obtaining \
            a copy. The above copyright notice and this permission notice shall be included.";
        let found = projects(&[
            (
                "Cargo.toml",
                "[package]\nname = \"root\"\nlicense-file = \"legal/TERMS\"\n\
                 [workspace]\n[workspace.package]\nlicense-file = \"legal/TERMS\"\n",
            ),
            ("legal/TERMS", mit),
            (
                "member/Cargo.toml",
                "[package]\nname = \"member\"\nlicense-file.workspace = true\n",
            ),
            (
                "escape/Cargo.toml",
                "[package]\nname = \"escape\"\nlicense-file = \"../../TERMS\"\n",
            ),
        ]);
        let licenses: Vec<_> = found.iter().map(|p| pair(&p.license)).collect();
        assert_eq!(
            licenses,
            [
                Some(("MIT", "legal/TERMS")),
                None,
                Some(("MIT", "legal/TERMS")),
            ]
        );
    }
}
