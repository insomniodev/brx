//! Container images, from Dockerfiles and Compose files.

use std::path::Path;

use super::{Ecosystem, Fact, Project, Tree};

/// Compose files, in the order Docker Compose looks for them.
const COMPOSE_FILES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];

/// Whether a file with this name is Docker evidence: a Compose file, or a
/// Dockerfile or Containerfile, also as `Dockerfile.dev` or `api.Dockerfile`.
pub fn is_project_file(name: &str) -> bool {
    COMPOSE_FILES.contains(&name) || is_dockerfile(name)
}

/// Whether a file with this name is a Dockerfile.
fn is_dockerfile(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["dockerfile", "containerfile"].iter().any(|stem| {
        name == *stem
            || name
                .strip_prefix(stem)
                .is_some_and(|rest| rest.len() > 1 && rest.starts_with('.'))
            || name
                .strip_suffix(stem)
                .is_some_and(|rest| rest.len() > 1 && rest.ends_with('.'))
    })
}

/// The Docker project in `dir`, if it has a Compose file or a Dockerfile:
/// the Compose file is its manifest when there is one, else `Dockerfile`,
/// else the first Dockerfile by name.
pub fn detect(tree: &Tree, dir: &Path) -> Option<Project> {
    if let Some(compose) = tree.first_of(dir, &COMPOSE_FILES) {
        let evidence = tree.evidence(dir, compose);
        let tool = Fact::new("Docker Compose", &evidence);
        let mut project = Project::new(tree, dir, Ecosystem::Docker, compose, tool);
        let name = tree.read(dir, compose).and_then(|text| compose_name(&text));
        project.name = name.map(|name| Fact::new(name, &evidence));
        return Some(project);
    }
    let dockerfile = if tree.has(dir, "Dockerfile") {
        "Dockerfile"
    } else {
        tree.names(dir).find(|name| is_dockerfile(name))?
    };
    let tool = Fact::new("Docker", &tree.evidence(dir, dockerfile));
    Some(Project::new(tree, dir, Ecosystem::Docker, dockerfile, tool))
}

/// The top-level `name:` of a Compose file, the project name, if it is
/// written plainly on one line.
fn compose_name(text: &str) -> Option<String> {
    let line = text.lines().find_map(|line| line.strip_prefix("name:"))?;
    let name = line.split(" #").next().unwrap_or(line).trim();
    let name = name.trim_matches(|c| c == '"' || c == '\'');
    (!name.is_empty() && !name.contains("${")).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dockerfiles_go_by_their_names() {
        for name in [
            "Dockerfile",
            "dockerfile",
            "Dockerfile.dev",
            "api.Dockerfile",
            "Containerfile",
        ] {
            assert!(is_dockerfile(name), "{name}");
        }
        for name in ["Dockerfile.", ".dockerfile", "Dockerfiles", "mydockerfile"] {
            assert!(!is_dockerfile(name), "{name}");
        }
    }

    #[test]
    fn a_dockerfile_alone_is_built_with_docker() {
        let found = super::super::tests::projects(&[
            ("a/web.Dockerfile", "FROM scratch\n"),
            ("a/api.Dockerfile", "FROM scratch\n"),
        ]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest, "a/api.Dockerfile");
        assert_eq!(found[0].build_tool.value, "Docker");
    }

    #[test]
    fn reads_the_compose_project_name() {
        assert_eq!(
            compose_name("services:\nname: \"shop\" # x\n"),
            Some("shop".into())
        );
        assert_eq!(compose_name("services:\n  name: nested\n"), None);
        assert_eq!(compose_name("name: ${PROJECT}\n"), None);
    }
}
