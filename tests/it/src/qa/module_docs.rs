//! Check that no module is documented both where it is declared and in its own file.
//!
//! `rustdoc` joins both places without a paragraph break, so the two run together and often
//! repeat each other. Clippy's `mixed_attributes_style` skips modules in their own files.
//!
//! To keep this simple, documentation that is conditional or isn't a string literal is ignored, and
//! so are modules in macros. Conditional `path` attributes are ignored too, so the check fails if a
//! module has no other file.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use gix_error::{OptionExt, Result, ResultExt, bail, message};
use serde_json::Value;
use syn::{Attribute, Expr, ExprLit, Item, Lit, Meta, ext::IdentExt};

/// Packages with copied upstream sources, which should remain easy to update.
const EXEMPT: &[&str] = &["gix-reqwest"];

/// Pairs of the file that declares a module and the module's own file, with documentation in both.
type Doubled = BTreeSet<(PathBuf, PathBuf)>;

pub fn check(metadata: &Value) -> Result<()> {
    let mut doubled = Doubled::new();
    for package in metadata["packages"]
        .as_array()
        .ok_or_raise(|| message("missing packages"))?
    {
        if package["name"].as_str().is_some_and(|name| EXEMPT.contains(&name)) {
            continue;
        }
        for target in package["targets"]
            .as_array()
            .ok_or_raise(|| message("missing targets"))?
        {
            let root = target["src_path"]
                .as_str()
                .ok_or_raise(|| message("missing target source path"))?;
            check_target(Path::new(root), &mut doubled)?;
        }
    }
    for (declared_in, own_file) in &doubled {
        eprintln!(
            "{} is documented there and where it is declared in {}",
            own_file.display(),
            declared_in.display()
        );
    }
    if !doubled.is_empty() {
        bail!(message!(
            "{} modules are documented twice; keep all documentation in one place",
            doubled.len()
        ));
    }
    Ok(())
}

fn check_target(root: &Path, doubled: &mut Doubled) -> Result<()> {
    check_items(&parse(root)?.items, root, parent(root), parent(root), 0, doubled)
}

/// Check modules in `items` of `file`, adding those documented twice to `doubled`.
///
/// Their files are in `directory`, or at a `path` relative to `base`. `depth` is how many modules they are nested in.
fn check_items(
    items: &[Item],
    file: &Path,
    directory: &Path,
    base: &Path,
    depth: usize,
    doubled: &mut Doubled,
) -> Result<()> {
    // As `cfg` is ignored, files can seem to include each other endlessly.
    if depth > 100 {
        bail!(message!("Modules are nested too deeply in {}", file.display()));
    }
    for item in items {
        let Item::Mod(module) = item else { continue };
        let custom = module.attrs.iter().find_map(|attr| string_value(attr, "path"));
        let mut directory = match &custom {
            Some(relative) => base.join(relative),
            None => directory.join(module.ident.unraw().to_string()),
        };
        if let Some((_, items)) = &module.content {
            check_items(items, file, &directory, &directory, depth + 1, doubled)?;
            continue;
        }
        let mut path = directory.with_extension("rs");
        if custom.is_some() {
            path = directory;
            directory = parent(&path).into();
        } else if !path.is_file() {
            path = directory.join("mod.rs");
        }
        let parsed = parse(&path)?;
        if has_docs(&module.attrs) && has_docs(&parsed.attrs) {
            doubled.insert((file.into(), path.clone()));
        }
        check_items(&parsed.items, &path, &directory, parent(&path), depth + 1, doubled)?;
    }
    Ok(())
}

fn parse(path: &Path) -> Result<syn::File> {
    let source = std::fs::read_to_string(path).or_raise(|| message!("Read {}", path.display()))?;
    syn::parse_file(&source).or_raise(|| message!("Parse {}", path.display()))
}

fn parent(path: &Path) -> &Path {
    path.parent().expect("source files are in a directory")
}

/// Look for documentation in `attributes`. Ignore empty documentation, which is used to satisfy `missing_docs`.
fn has_docs(attributes: &[Attribute]) -> bool {
    attributes
        .iter()
        .any(|attr| string_value(attr, "doc").is_some_and(|text| !text.trim().is_empty()))
}

fn string_value(attribute: &Attribute, name: &str) -> Option<String> {
    match &attribute.meta {
        Meta::NameValue(pair) if pair.path.is_ident(name) => match &pair.value {
            Expr::Lit(ExprLit {
                lit: Lit::Str(text), ..
            }) => Some(text.value()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gix_testtools::tempfile;

    /// Write `files` and return the own file of each module that is documented twice, starting at `lib.rs`.
    fn doubled(files: &[(&str, &str)]) -> gix_error::TestResult<Vec<PathBuf>> {
        let dir = tempfile::tempdir()?;
        for (path, content) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(parent(&path))?;
            std::fs::write(path, content)?;
        }
        let mut doubled = Doubled::new();
        check_target(&dir.path().join("lib.rs"), &mut doubled)?;
        Ok(doubled
            .iter()
            .map(|(_, own_file)| own_file.strip_prefix(dir.path()).expect("in directory").into())
            .collect())
    }

    #[test]
    fn only_documentation_in_both_places_is_reported() -> gix_error::TestResult {
        for (declaration, own, expected) in [
            (
                "/// Outer.
                #[cfg(unix)]
                pub mod a;",
                "// License

                //! Inner.",
                true,
            ),
            (
                "/** Outer. */ mod a;",
                "#![allow(unused)]
                /*! Inner. */",
                true,
            ),
            (
                "/// Outer.
                mod a;",
                "/// An item.
                fn f() {}",
                false,
            ),
            (
                "///
                mod a;",
                "//! Inner.",
                false,
            ),
            (
                "/// Outer.
                mod a;",
                "//!",
                false,
            ),
            (
                "/// An item.
                fn f() {}
                // Outer.
                #[doc(hidden)] mod a;",
                "//! Inner.",
                false,
            ),
        ] {
            for file in ["a.rs", "a/mod.rs"] {
                assert_eq!(
                    doubled(&[("lib.rs", declaration), (file, own)])?.len(),
                    usize::from(expected),
                    "{declaration:?} with {own:?} in {file}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn module_files_are_found_like_the_compiler_does() -> gix_error::TestResult {
        let leaf = "/// Outer.
            mod leaf;";
        for (declaration, file, leaf_file) in [
            ("mod a;", "a.rs", "a/leaf.rs"),
            ("mod a;", "a/mod.rs", "a/leaf.rs"),
            ("#[path = \"b/c.rs\"] mod a;", "b/c.rs", "b/leaf.rs"),
            ("mod r#type;", "type.rs", "type/leaf.rs"),
            ("mod x { mod a; }", "x/a.rs", "x/a/leaf.rs"),
            ("#[path = \"b\"] mod x { mod a; }", "b/a.rs", "b/a/leaf.rs"),
            ("mod x { #[path = \"b/c.rs\"] mod a; }", "x/b/c.rs", "x/b/leaf.rs"),
        ] {
            assert_eq!(
                doubled(&[("lib.rs", declaration), (file, leaf), (leaf_file, "//! Inner.")])?,
                [Path::new(leaf_file)],
                "{declaration:?} is in {file}"
            );
        }
        Ok(())
    }

    #[test]
    fn unreadable_modules_are_errors() {
        assert!(
            doubled(&[("lib.rs", "mod missing;")]).is_err(),
            "a missing file must not count as checked"
        );
        assert!(
            doubled(&[("lib.rs", "mod a;"), ("a.rs", "fn {")]).is_err(),
            "an invalid file must not count as checked"
        );
    }

    #[test]
    fn modules_that_include_each_other_are_errors() {
        assert!(
            doubled(&[
                ("lib.rs", "mod a;"),
                ("a.rs", "#[cfg(test)] #[path = \"b.rs\"] mod b;"),
                ("b.rs", "#[cfg(not(test))] #[path = \"a.rs\"] mod a;"),
            ])
            .is_err(),
            "following modules endlessly must not overflow the stack"
        );
    }
}
