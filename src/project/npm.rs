//! JavaScript and TypeScript packages, from `package.json`.

use std::path::Path;

use serde_json::Value;

use super::{Ecosystem, Fact, Project, Tree};

/// The manifest's name.
const MANIFEST: &str = "package.json";

/// Lock files, in order of preference, and the package manager each shows.
const LOCK_FILES: [(&str, &str); 6] = [
    ("package-lock.json", "npm"),
    ("npm-shrinkwrap.json", "npm"),
    ("yarn.lock", "Yarn"),
    ("pnpm-lock.yaml", "pnpm"),
    ("bun.lock", "Bun"),
    ("bun.lockb", "Bun"),
];

/// Package managers as `packageManager` names them, and as people do.
const MANAGERS: [(&str, &str); 4] = [
    ("npm", "npm"),
    ("yarn", "Yarn"),
    ("pnpm", "pnpm"),
    ("bun", "Bun"),
];

/// Frameworks a dependency shows, meta-frameworks before what they build on.
const FRAMEWORKS: [(&str, &str); 22] = [
    ("next", "Next.js"),
    ("nuxt", "Nuxt"),
    ("@sveltejs/kit", "SvelteKit"),
    ("astro", "Astro"),
    ("@remix-run/react", "Remix"),
    ("@remix-run/node", "Remix"),
    ("gatsby", "Gatsby"),
    ("@angular/core", "Angular"),
    ("@nestjs/core", "NestJS"),
    ("electron", "Electron"),
    ("react-native", "React Native"),
    ("solid-js", "Solid"),
    ("svelte", "Svelte"),
    ("vue", "Vue"),
    ("preact", "Preact"),
    ("react", "React"),
    ("express", "Express"),
    ("fastify", "Fastify"),
    ("koa", "Koa"),
    ("hono", "Hono"),
    ("lit", "Lit"),
    ("ember-source", "Ember"),
];

/// Whether a file with this name is npm evidence.
pub fn is_project_file(name: &str) -> bool {
    name == MANIFEST || LOCK_FILES.iter().any(|(lock, _)| *lock == name)
}

/// The package in `dir`, if it has a `package.json`.
pub fn detect(tree: &Tree, dir: &Path) -> Option<Project> {
    if !tree.has(dir, MANIFEST) {
        return None;
    }
    let manifest = tree.evidence(dir, MANIFEST);
    let package: Option<Value> = tree
        .read(dir, MANIFEST)
        .and_then(|text| serde_json::from_str(&text).ok());
    let package = package.as_ref();
    let field = |key: &str| package.and_then(|package| package.get(key));

    let declared = field("packageManager").and_then(Value::as_str).map(|spec| {
        let name = spec.split('@').next().unwrap_or(spec);
        let known = MANAGERS.iter().find(|(key, _)| *key == name);
        Fact::new(known.map_or(name, |(_, manager)| *manager), &manifest)
    });
    let tool = declared
        .or_else(|| lock_file(tree, dir))
        .unwrap_or_else(|| Fact::new("npm", &manifest));
    let mut project = Project::new(tree, dir, Ecosystem::Npm, MANIFEST, tool);

    let text = |key| field(key).and_then(Value::as_str);
    project.name = text("name").map(|name| Fact::new(name, &manifest));
    let license = text("license").or_else(|| {
        let old = field("license").and_then(|license| license.get("type"));
        old.and_then(Value::as_str)
    });
    project.license = license.map(|license| Fact::new(license, &manifest));
    let depends = |name: &str| {
        ["dependencies", "devDependencies"].iter().any(|key| {
            let dependencies = field(key).and_then(Value::as_object);
            dependencies.is_some_and(|dependencies| dependencies.contains_key(name))
        })
    };
    let framework = super::framework(&FRAMEWORKS, depends);
    project.framework = framework.map(|framework| Fact::new(framework, &manifest));
    Some(project)
}

/// The package manager the nearest lock file shows, in `dir` or, for a
/// workspace's packages, a directory above it.
fn lock_file(tree: &Tree, dir: &Path) -> Option<Fact> {
    dir.ancestors().find_map(|dir| {
        let (lock, manager) = LOCK_FILES.iter().find(|(lock, _)| tree.has(dir, lock))?;
        Some(Fact::new(*manager, &tree.evidence(dir, lock)))
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{pair, projects};

    #[test]
    fn the_declared_manager_wins_over_lock_files_then_npm() {
        let found = projects(&[
            (
                "a/package.json",
                r#"{"packageManager": "yarn@4.1.0+sha256.abc"}"#,
            ),
            ("a/package-lock.json", "{}"),
            (
                "b/package.json",
                r#"{"name": "b", "license": {"type": "ISC"}}"#,
            ),
            ("c/package.json", "{}"),
            ("c/bun.lockb", ""),
            (
                "c/inner/package.json",
                r#"{"devDependencies": {"vue": "3"}}"#,
            ),
        ]);
        let tools: Vec<_> = found
            .iter()
            .map(|p| (p.build_tool.value.as_str(), p.build_tool.evidence.as_str()))
            .collect();
        assert_eq!(
            tools,
            [
                ("Yarn", "a/package.json"),
                ("npm", "b/package.json"),
                ("Bun", "c/bun.lockb"),
                ("Bun", "c/bun.lockb"),
            ]
        );
        assert_eq!(pair(&found[1].license), Some(("ISC", "b/package.json")));
        assert_eq!(
            pair(&found[3].framework),
            Some(("Vue", "c/inner/package.json"))
        );
    }

    #[test]
    fn a_meta_framework_wins_over_the_library_it_builds_on() {
        let found = projects(&[(
            "package.json",
            r#"{"dependencies": {"react": "19", "express": "5"}, "devDependencies": {"@remix-run/node": "2"}}"#,
        )]);
        assert_eq!(found[0].framework.as_ref().unwrap().value, "Remix");
    }
}
