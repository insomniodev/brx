//! Go modules, from `go.mod`.

use std::path::Path;

use super::{Ecosystem, Fact, Project, Tree};

/// The manifest's name.
const MANIFEST: &str = "go.mod";

/// Frameworks a required module shows, most telling first, by module path
/// without any `/vN` major version suffix.
const FRAMEWORKS: [(&str, &str); 7] = [
    ("github.com/gin-gonic/gin", "Gin"),
    ("github.com/labstack/echo", "Echo"),
    ("github.com/gofiber/fiber", "Fiber"),
    ("github.com/go-chi/chi", "chi"),
    ("github.com/gorilla/mux", "Gorilla"),
    ("github.com/beego/beego", "Beego"),
    ("github.com/spf13/cobra", "Cobra"),
];

/// Whether a file with this name is Go evidence.
pub fn is_project_file(name: &str) -> bool {
    name == MANIFEST
}

/// The Go module in `dir`, if it has a `go.mod`.
pub fn detect(tree: &Tree, dir: &Path) -> Option<Project> {
    if !tree.has(dir, MANIFEST) {
        return None;
    }
    let manifest = tree.evidence(dir, MANIFEST);
    let tool = Fact::new("Go", &manifest);
    let mut project = Project::new(tree, dir, Ecosystem::Go, MANIFEST, tool);
    let Some(text) = tree.read(dir, MANIFEST) else {
        return Some(project);
    };
    let (module, requires) = parse(&text);
    project.name = module.map(|module| Fact::new(module, &manifest));
    let depends = |path: &str| {
        requires.iter().any(|required| {
            let rest = required.strip_prefix(path);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with("/v"))
        })
    };
    let framework = super::framework(&FRAMEWORKS, depends);
    project.framework = framework.map(|framework| Fact::new(framework, &manifest));
    Some(project)
}

/// The module path a `go.mod` declares and the module paths it requires.
fn parse(text: &str) -> (Option<String>, Vec<String>) {
    let (mut module, mut requires) = (None, Vec::new());
    // The directive of the `( ... )` block being read, if any.
    let mut block: Option<&str> = None;
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or("");
        let mut words = line.split_whitespace();
        let Some(first) = words.next() else {
            continue;
        };
        if block.is_some() {
            if first == ")" {
                block = None;
            } else if block == Some("require") {
                requires.push(unquote(first));
            }
            continue;
        }
        let second = words.next();
        if second == Some("(") {
            block = Some(first);
            continue;
        }
        match (first, second) {
            ("module", Some(path)) => module = Some(unquote(path)),
            ("require", Some(path)) => requires.push(unquote(path)),
            _ => {}
        }
    }
    (module, requires)
}

/// A module path without the quotes `go.mod` allows around it.
fn unquote(path: &str) -> String {
    path.trim_matches(|c| c == '"' || c == '`').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_module_and_its_requirements() {
        let text = "// a comment\nmodule \"example.com/app\" // trailing\n\ngo 1.23\n\n\
            require github.com/spf13/cobra v1.8.0\n\
            require (\n\tgithub.com/gofiber/fiber/v2 v2.52.0\n\t// golang.org/x/no v1\n)\n\
            replace (\n\texample.com/x => ../x\n)\n";
        let (module, requires) = parse(text);
        assert_eq!(module.as_deref(), Some("example.com/app"));
        assert_eq!(
            requires,
            ["github.com/spf13/cobra", "github.com/gofiber/fiber/v2"]
        );
    }

    #[test]
    fn prefers_a_web_framework_and_matches_major_versions() {
        let found = super::super::tests::projects(&[(
            "go.mod",
            "module m\nrequire (\n github.com/spf13/cobra v1\n github.com/labstack/echo/v4 v4.1\n github.com/gin-gonic/ginx v1\n)\n",
        )]);
        assert_eq!(found[0].framework.as_ref().unwrap().value, "Echo");
    }
}
