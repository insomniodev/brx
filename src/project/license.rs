//! Telling a project's license from the text of its license file.

use std::path::Path;

use super::{Fact, Tree};

/// The names license files go by, lowercased, before any suffix.
const STEMS: [&str; 4] = ["license", "licence", "copying", "unlicense"];

/// The extensions a license file may have after a `.`, lowercased.
const EXTENSIONS: [&str; 6] = ["md", "txt", "markdown", "rst", "adoc", "lesser"];

/// Whether a file with this name is a license file: `LICENSE`, `LICENCE`,
/// `COPYING` or `UNLICENSE` in any case, alone, with a text extension, or
/// followed by `-` and anything, as in `LICENSE-MIT`.
pub fn is_license_file(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    STEMS.iter().any(|stem| match name.strip_prefix(stem) {
        Some("") => true,
        Some(rest) => {
            rest.strip_prefix('.')
                .is_some_and(|extension| EXTENSIONS.contains(&extension))
                || rest.len() > 1 && rest.starts_with('-')
        }
        None => false,
    })
}

/// The license of the project in `dir`, from the license files of the
/// nearest directory, `dir` or one above it within the root, that has any:
/// known only when each of them is a license brx knows, and the same one.
pub fn from_files(tree: &Tree, dir: &Path) -> Option<Fact> {
    let holder = dir
        .ancestors()
        .find(|dir| tree.names(dir).any(is_license_file))?;
    let mut found: Option<Fact> = None;
    for name in tree.names(holder).filter(|name| is_license_file(name)) {
        let license = identify(&tree.read(holder, name)?)?;
        match &found {
            Some(fact) if fact.value != license => return None,
            Some(_) => {}
            None => found = Some(Fact::new(license, &tree.evidence(holder, name))),
        }
    }
    found
}

/// The SPDX identifier of the license whose text `text` is, when it
/// unmistakably is one brx knows.
pub fn identify(text: &str) -> Option<&'static str> {
    let text = normalize(text);
    // A title is near the top and its version follows it; a notice further
    // down may name other licenses.
    let head: String = text.chars().take(400).collect();
    let titled =
        |title: &str, version: &str| head.contains(&normalize(&format!("{title} {version}")));
    let says = |phrase: &str| text.contains(&normalize(phrase));

    if says("this is free and unencumbered software released into the public domain") {
        return Some("Unlicense");
    }
    if titled("Apache License", "Version 2.0, January 2004") {
        return Some("Apache-2.0");
    }
    if titled("Mozilla Public License", "Version 2.0") {
        return Some("MPL-2.0");
    }
    if titled(
        "GNU Affero General Public License",
        "Version 3, 19 November 2007",
    ) {
        return Some("AGPL-3.0");
    }
    if titled(
        "GNU Lesser General Public License",
        "Version 3, 29 June 2007",
    ) {
        return Some("LGPL-3.0");
    }
    if titled(
        "GNU Lesser General Public License",
        "Version 2.1, February 1999",
    ) {
        return Some("LGPL-2.1");
    }
    if titled("GNU General Public License", "Version 3, 29 June 2007") {
        return Some("GPL-3.0");
    }
    if titled("GNU General Public License", "Version 2, June 1991") {
        return Some("GPL-2.0");
    }
    if says("permission to use, copy, modify, and/or distribute this software for any purpose")
        || says(
            "permission to use, copy, modify, and distribute this software for any purpose with or without fee",
        )
    {
        return Some("ISC");
    }
    if says("permission is hereby granted, free of charge, to any person obtaining a copy")
        && says("the above copyright notice and this permission notice shall be included")
    {
        return Some("MIT");
    }
    if says(
        "redistribution and use in source and binary forms, with or without modification, are permitted",
    ) && !says("all advertising materials")
    {
        let third = says("neither the name") || says("may be used to endorse or promote products");
        return Some(if third {
            "BSD-3-Clause"
        } else {
            "BSD-2-Clause"
        });
    }
    None
}

/// `text` lowercased, with each run of anything but letters and digits made
/// one space, so that wrapping and punctuation do not matter.
fn normalize(text: &str) -> String {
    let mut normal = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_alphanumeric() {
            normal.extend(c.to_lowercase());
        } else if !normal.ends_with(' ') {
            normal.push(' ');
        }
    }
    normal
}

#[cfg(test)]
mod tests {
    use super::super::tests::{pair, projects};
    use super::*;

    const MIT: &str = "Permission is hereby granted, free of charge, to any person \
        obtaining a copy of this software... The above copyright notice and this \
        permission notice shall be included in all copies.";

    #[test]
    fn identifies_well_known_license_texts() {
        assert_eq!(identify(&format!("MIT License\n\n{MIT}")), Some("MIT"));
        assert_eq!(
            identify(
                "                                 Apache License\n                           Version 2.0, January 2004\n"
            ),
            Some("Apache-2.0")
        );
        assert_eq!(
            identify(
                "GNU GENERAL PUBLIC LICENSE\nVersion 3, 29 June 2007\n... GNU Lesser General Public License ..."
            ),
            Some("GPL-3.0")
        );
        assert_eq!(
            identify("GNU LESSER GENERAL PUBLIC LICENSE\nVersion 3, 29 June 2007\n"),
            Some("LGPL-3.0")
        );
        assert_eq!(
            identify(
                "ISC License\n\nPermission to use, copy, modify, and/or distribute this software for any purpose"
            ),
            Some("ISC")
        );
        let bsd = "Redistribution and use in source and binary forms, with or without \
            modification, are permitted provided that the following conditions are met:";
        assert_eq!(identify(bsd), Some("BSD-2-Clause"));
        assert_eq!(
            identify(&format!(
                "{bsd} 3. Neither the name of the copyright holder"
            )),
            Some("BSD-3-Clause")
        );
        assert_eq!(identify(&format!("{bsd} All advertising materials")), None);
        assert_eq!(identify("Copyright 2026. All rights reserved."), None);
        // A notice that names a license is not its text.
        assert_eq!(
            identify("Licensed under the Apache License, Version 2.0 (the \"License\");"),
            None
        );
        assert_eq!(
            identify(
                "Copyright 2026 Someone\n\nThis program is free software: you can \
                redistribute it under the terms of the GNU General Public License, version 3."
            ),
            None
        );
    }

    #[test]
    fn license_files_go_by_their_names() {
        for name in [
            "LICENSE",
            "license.md",
            "LICENCE.txt",
            "COPYING",
            "LICENSE-APACHE",
            "UNLICENSE",
        ] {
            assert!(is_license_file(name), "{name}");
        }
        for name in ["license.rs", "licenses", "LICENSE-", "copying.py"] {
            assert!(!is_license_file(name), "{name}");
        }
    }

    #[test]
    fn the_nearest_license_files_decide_and_must_agree() {
        let found = projects(&[
            ("LICENSE", MIT),
            ("a/go.mod", "module a\n"),
            ("b/go.mod", "module b\n"),
            ("b/LICENSE", "All rights reserved."),
            ("c/go.mod", "module c\n"),
            ("c/LICENSE-MIT", MIT),
            ("c/LICENSE.md", MIT),
            ("d/go.mod", "module d\n"),
            ("d/LICENSE-MIT", MIT),
            (
                "d/LICENSE-APACHE",
                "Apache License\nVersion 2.0, January 2004",
            ),
        ]);
        let licenses: Vec<_> = found.iter().map(|p| pair(&p.license)).collect();
        assert_eq!(
            licenses,
            [
                Some(("MIT", "LICENSE")),
                None,
                Some(("MIT", "c/LICENSE-MIT")),
                None,
            ]
        );
    }
}
