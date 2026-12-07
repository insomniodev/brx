//! Maven projects, from `pom.xml`.

use std::path::Path;

use super::{Ecosystem, Fact, Project, Tree};

/// The manifest's name.
const MANIFEST: &str = "pom.xml";

/// Frameworks a parent or dependency group shows, most telling first.
const FRAMEWORKS: [(&str, &str); 5] = [
    ("org.springframework.boot", "Spring Boot"),
    ("io.quarkus", "Quarkus"),
    ("io.quarkus.platform", "Quarkus"),
    ("io.micronaut", "Micronaut"),
    ("io.micronaut.platform", "Micronaut"),
];

/// Where in a POM the group of a parent or dependency is.
const GROUP_PATHS: [&str; 3] = [
    "project/parent/groupId",
    "project/dependencies/dependency/groupId",
    "project/dependencyManagement/dependencies/dependency/groupId",
];

/// Whether a file with this name is Maven evidence.
pub fn is_project_file(name: &str) -> bool {
    name == MANIFEST
}

/// The Maven project in `dir`, if it has a `pom.xml`. Its name is its own
/// `artifactId`, not its parent's.
pub fn detect(tree: &Tree, dir: &Path) -> Option<Project> {
    if !tree.has(dir, MANIFEST) {
        return None;
    }
    let manifest = tree.evidence(dir, MANIFEST);
    let tool = Fact::new("Maven", &manifest);
    let mut project = Project::new(tree, dir, Ecosystem::Maven, MANIFEST, tool);
    let Some(elements) = tree.read(dir, MANIFEST).and_then(|text| elements(&text)) else {
        return Some(project);
    };
    let first = |path: &str| {
        let found = elements
            .iter()
            .find(|(p, text)| p == path && !text.is_empty());
        found.map(|(_, text)| Fact::new(text.as_str(), &manifest))
    };
    project.name = first("project/artifactId");
    project.license = first("project/licenses/license/name");
    let depends = |group: &str| {
        let paths = GROUP_PATHS.iter();
        elements
            .iter()
            .any(|(path, text)| text == group && paths.clone().any(|p| p == path))
    };
    let framework = super::framework(&FRAMEWORKS, depends);
    project.framework = framework.map(|framework| Fact::new(framework, &manifest));
    Some(project)
}

/// Each element of an XML document that holds text, as its path of
/// `/`-separated local names from the document element and its trimmed
/// text, in document order; `None` when the document is malformed.
/// Comments, processing instructions and declarations are skipped.
fn elements(xml: &str) -> Option<Vec<(String, String)>> {
    let mut found = Vec::new();
    // The open elements, each with the text it holds so far.
    let mut open: Vec<(String, String)> = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find('<') {
        if let Some((_, text)) = open.last_mut() {
            text.push_str(&unescape(&rest[..start]));
        }
        rest = &rest[start..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = &after[after.find("-->")? + 3..];
        } else if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let end = after.find("]]>")?;
            if let Some((_, text)) = open.last_mut() {
                text.push_str(&after[..end]);
            }
            rest = &after[end + 3..];
        } else if let Some(after) = rest.strip_prefix("<?") {
            rest = &after[after.find("?>")? + 2..];
        } else if rest.starts_with("<!") {
            rest = &rest[rest.find('>')? + 1..];
        } else if let Some(after) = rest.strip_prefix("</") {
            let end = after.find('>')?;
            let (name, text) = open.pop()?;
            if local(after[..end].trim()) != name {
                return None;
            }
            let path: Vec<_> = open.iter().map(|(name, _)| name.as_str()).collect();
            let path = [path.as_slice(), &[name.as_str()]].concat().join("/");
            found.push((path, text.trim().to_owned()));
            rest = &after[end + 1..];
        } else {
            let end = tag_end(rest)?;
            let tag = &rest[1..end];
            let (tag, empty) = match tag.strip_suffix('/') {
                Some(tag) => (tag, true),
                None => (tag, false),
            };
            let name = tag.split_whitespace().next()?;
            if !empty {
                open.push((local(name).to_owned(), String::new()));
            }
            rest = &rest[end + 1..];
        }
    }
    open.is_empty().then_some(found)
}

/// The index of the `>` that ends the tag `tag` starts with, past any `>`
/// in a quoted attribute value.
fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in tag.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

/// An element name without its namespace prefix.
fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// `text` with XML's predefined entities replaced by what they stand for.
fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_text_of_each_element_by_its_path() {
        let xml = "<?xml version=\"1.0\"?>\n<!DOCTYPE x>\n\
            <p:project xmlns:p=\"urn:x\" a='>'>\n<!-- <b>no</b> -->\
            <name>A &amp; B</name><empty/><c><![CDATA[<raw>]]></c></p:project>";
        assert_eq!(
            elements(xml).unwrap(),
            [
                ("project/name".to_owned(), "A & B".to_owned()),
                ("project/c".to_owned(), "<raw>".to_owned()),
                ("project".to_owned(), String::new()),
            ]
        );
        assert_eq!(elements("<a><b></a>"), None);
        assert_eq!(elements("<a>"), None);
    }

    #[test]
    fn a_dependency_management_import_shows_the_framework() {
        let found = super::super::tests::projects(&[(
            "pom.xml",
            "<project><parent><groupId>com.acme</groupId><artifactId>base</artifactId></parent>\
             <artifactId>svc</artifactId><dependencyManagement><dependencies><dependency>\
             <groupId>io.quarkus.platform</groupId></dependency></dependencies>\
             </dependencyManagement></project>",
        )]);
        assert_eq!(found[0].name.as_ref().unwrap().value, "svc");
        assert_eq!(found[0].framework.as_ref().unwrap().value, "Quarkus");
    }
}
