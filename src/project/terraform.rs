//! Terraform configurations, from their `.tf` files.

use std::path::Path;

use super::{Ecosystem, Fact, Project, Tree};

/// Whether a file with this name is Terraform configuration.
pub fn is_project_file(name: &str) -> bool {
    [".tf", ".tf.json"]
        .iter()
        .any(|suffix| name.len() > suffix.len() && name.ends_with(suffix))
}

/// The Terraform configuration in `dir`, if it has `.tf` files: `main.tf`
/// is its manifest when there is one, else the first by name.
pub fn detect(tree: &Tree, dir: &Path) -> Option<Project> {
    let manifest = if tree.has(dir, "main.tf") {
        "main.tf"
    } else {
        tree.names(dir).find(|name| is_project_file(name))?
    };
    let tool = Fact::new("Terraform", &tree.evidence(dir, manifest));
    Some(Project::new(
        tree,
        dir,
        Ecosystem::Terraform,
        manifest,
        tool,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_file_by_name_stands_in_for_main_tf() {
        let found = super::super::tests::projects(&[
            ("net/variables.tf", ""),
            ("net/outputs.tf.json", "{}"),
        ]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest, "net/outputs.tf.json");
        assert!(!is_project_file(".tf"));
    }
}
