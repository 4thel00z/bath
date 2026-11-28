//! Catalog of well-known environment variables and the kind/separator they use.

use crate::config::{CustomVarDef, VarKind};
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::Path;

const BUILTIN: &str = include_str!("catalog.toml");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownVar {
    pub name: String,
    pub kind: VarKind,
    pub separator: String,
    pub group: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VarPattern {
    pub pattern: String,
    pub kind: VarKind,
    pub separator: String,
    pub group: String,
}

/// Result of looking a name up: the inferred definition and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogMatch {
    pub def: CustomVarDef,
    pub group: String,
    pub pattern: Option<String>,
}

impl CatalogMatch {
    /// Short human label, e.g. `postgres` or `PG* · postgres`.
    pub fn label(&self) -> String {
        let Some(pattern) = &self.pattern else {
            return self.group.clone();
        };
        if self.group.is_empty() {
            return pattern.clone();
        }
        format!("{pattern} · {}", self.group)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    pub vars: Vec<KnownVar>,
    pub patterns: Vec<VarPattern>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    var: Vec<RawVar>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVar {
    name: Option<String>,
    pattern: Option<String>,
    kind: String,
    separator: Option<String>,
    group: Option<String>,
}

impl Catalog {
    /// The catalog compiled into the binary.
    pub fn builtin() -> Catalog {
        Catalog::parse(BUILTIN).unwrap_or_default()
    }

    /// Built-in catalog merged with the user's `catalog.toml`, plus a warning
    /// when the user file exists but cannot be used.
    pub fn load() -> (Catalog, Option<String>) {
        let builtin = Catalog::builtin();
        let Some(dir) = crate::tui::theme::config_dir() else {
            return (builtin, None);
        };
        let path = dir.join("catalog.toml");
        match Catalog::read(&path) {
            Ok(Some(user)) => (user.merged_over(builtin), None),
            Ok(None) => (builtin, None),
            Err(e) => (builtin, Some(format!("catalog ignored: {e:#}"))),
        }
    }

    fn read(path: &Path) -> Result<Option<Catalog>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        Catalog::parse(&text)
            .with_context(|| format!("{}", path.display()))
            .map(Some)
    }

    pub fn parse(text: &str) -> Result<Catalog> {
        let raw: RawFile = toml::from_str(text)?;
        let mut catalog = Catalog::default();
        for (i, v) in raw.var.into_iter().enumerate() {
            let kind = match v.kind.as_str() {
                "scalar" => VarKind::Scalar,
                "list" => VarKind::List,
                other => bail!(
                    "var #{}: kind must be \"scalar\" or \"list\", got {other:?}",
                    i + 1
                ),
            };
            let separator = match kind {
                VarKind::Scalar => String::new(),
                VarKind::List => v.separator.unwrap_or_else(|| ":".to_string()),
            };
            if kind == VarKind::List && separator.is_empty() {
                bail!("var #{}: list separator must not be empty", i + 1);
            }
            let group = v.group.unwrap_or_default();
            match (v.name, v.pattern) {
                (Some(name), None) if is_var_name(&name) => catalog.vars.push(KnownVar {
                    name,
                    kind,
                    separator,
                    group,
                }),
                (Some(name), None) => {
                    bail!("var #{}: {name:?} is not a valid variable name", i + 1)
                }
                (None, Some(pattern)) if !pattern.trim().is_empty() => {
                    catalog.patterns.push(VarPattern {
                        pattern,
                        kind,
                        separator,
                        group,
                    })
                }
                _ => bail!("var #{}: set exactly one of `name` or `pattern`", i + 1),
            }
        }
        Ok(catalog)
    }

    /// `self` layered over `base`: same-named vars and identical patterns
    /// replace the base entry, and `self`'s patterns are tried first.
    pub fn merged_over(self, base: Catalog) -> Catalog {
        let mut vars: Vec<KnownVar> = base
            .vars
            .into_iter()
            .filter(|b| !self.vars.iter().any(|v| v.name == b.name))
            .collect();
        vars.extend(self.vars);
        let mut patterns = self.patterns;
        let inherited: Vec<VarPattern> = base
            .patterns
            .into_iter()
            .filter(|b| !patterns.iter().any(|p| p.pattern == b.pattern))
            .collect();
        patterns.extend(inherited);
        Catalog { vars, patterns }
    }

    /// Exact name first, then the first pattern that matches.
    pub fn lookup(&self, name: &str) -> Option<CatalogMatch> {
        if let Some(v) = self.vars.iter().find(|v| v.name == name) {
            return Some(CatalogMatch {
                def: CustomVarDef {
                    name: v.name.clone(),
                    kind: v.kind.clone(),
                    separator: v.separator.clone(),
                },
                group: v.group.clone(),
                pattern: None,
            });
        }
        if !is_var_name(name) {
            return None;
        }
        let p = self
            .patterns
            .iter()
            .find(|p| glob_match(&p.pattern, name))?;
        Some(CatalogMatch {
            def: CustomVarDef {
                name: name.to_string(),
                kind: p.kind.clone(),
                separator: p.separator.clone(),
            },
            group: p.group.clone(),
            pattern: Some(p.pattern.clone()),
        })
    }

    /// Known names containing `query` (case-insensitive), names starting
    /// with it first, then alphabetical.
    pub fn complete(&self, query: &str) -> Vec<&KnownVar> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<&KnownVar> = self
            .vars
            .iter()
            .filter(|v| v.name.to_lowercase().contains(&q))
            .collect();
        hits.sort_by_key(|v| (!v.name.to_lowercase().starts_with(&q), v.name.clone()));
        hits
    }
}

pub fn is_var_name(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Glob match where `*` matches any (possibly empty) run of characters.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let pieces: Vec<&str> = pattern.split('*').collect();
    let [first, middle @ .., last] = pieces.as_slice() else {
        return pattern == text;
    };
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    for piece in middle {
        let Some(at) = rest.find(piece) else {
            return false;
        };
        rest = &rest[at + piece.len()..];
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_parses_and_is_not_empty() {
        let catalog = Catalog::parse(BUILTIN).expect("built-in catalog must parse");
        assert!(catalog.vars.len() > 100);
        assert!(!catalog.patterns.is_empty());
    }

    #[test]
    fn builtin_catalog_has_no_duplicate_names() {
        let catalog = Catalog::builtin();
        let mut names: Vec<&str> = catalog.vars.iter().map(|v| v.name.as_str()).collect();
        names.sort();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len());
    }

    #[test]
    fn builtin_catalog_does_not_shadow_gcc_builtins() {
        let catalog = Catalog::builtin();
        for opt in crate::tui::state::builtin_var_options() {
            assert!(
                !catalog.vars.iter().any(|v| v.name == opt.name),
                "{} is already a builtin var",
                opt.name
            );
        }
    }

    #[test]
    fn lookup_exact_name() {
        let m = Catalog::builtin()
            .lookup("PGHOST")
            .expect("PGHOST is known");
        assert_eq!(m.def.kind, VarKind::Scalar);
        assert_eq!(m.group, "postgres");
        assert_eq!(m.pattern, None);
        assert_eq!(m.label(), "postgres");
    }

    #[test]
    fn lookup_exact_list_keeps_separator() {
        let m = Catalog::builtin()
            .lookup("GOPATH")
            .expect("GOPATH is known");
        assert_eq!(m.def.kind, VarKind::List);
        assert_eq!(m.def.separator, ":");
        let m = Catalog::builtin()
            .lookup("NO_PROXY")
            .expect("NO_PROXY is known");
        assert_eq!(m.def.separator, ",");
    }

    #[test]
    fn exact_name_beats_suffix_pattern() {
        let m = Catalog::builtin()
            .lookup("DOCKER_CERT_PATH")
            .expect("known");
        assert_eq!(m.def.kind, VarKind::Scalar);
    }

    #[test]
    fn lookup_prefix_pattern() {
        let m = Catalog::builtin().lookup("PGFOO").expect("PG* matches");
        assert_eq!(m.def.name, "PGFOO");
        assert_eq!(m.def.kind, VarKind::Scalar);
        assert_eq!(m.pattern.as_deref(), Some("PG*"));
        assert_eq!(m.label(), "PG* · postgres");
    }

    #[test]
    fn suffix_pattern_wins_over_prefix_pattern() {
        let m = Catalog::builtin()
            .lookup("AWS_PLUGIN_PATH")
            .expect("matches");
        assert_eq!(m.def.kind, VarKind::List);
        assert_eq!(m.def.separator, ":");
        let m = Catalog::builtin().lookup("MYTOOL_CFLAGS").expect("matches");
        assert_eq!(m.def.separator, " ");
    }

    #[test]
    fn lookup_rejects_invalid_names_and_unknowns() {
        let catalog = Catalog::builtin();
        assert_eq!(catalog.lookup("PG FOO"), None);
        assert_eq!(catalog.lookup(""), None);
        assert_eq!(catalog.lookup("SOMETHING_RANDOM"), None);
    }

    #[test]
    fn complete_is_case_insensitive_and_prefix_first() {
        let catalog = Catalog::builtin();
        let hits: Vec<&str> = catalog
            .complete("pghost")
            .iter()
            .map(|v| v.name.as_str())
            .collect();
        assert_eq!(hits.first(), Some(&"PGHOST"));
        assert!(hits.contains(&"PGHOSTADDR"));

        let hits = catalog.complete("region");
        assert!(hits.iter().any(|v| v.name == "AWS_REGION"));
        assert!(catalog.complete("  ").is_empty());
    }

    #[test]
    fn user_catalog_overrides_and_extends_builtin() {
        let user = Catalog::parse(
            r#"
            [[var]]
            name = "PGHOST"
            kind = "list"
            separator = ","
            group = "mine"

            [[var]]
            name = "ACME_TOKEN"
            kind = "scalar"
            group = "acme"

            [[var]]
            pattern = "PG*"
            kind = "list"
            separator = ";"
            "#,
        )
        .expect("valid");
        let merged = user.merged_over(Catalog::builtin());

        let m = merged.lookup("PGHOST").expect("known");
        assert_eq!(m.def.separator, ",");
        assert_eq!(m.group, "mine");
        assert_eq!(merged.vars.iter().filter(|v| v.name == "PGHOST").count(), 1);
        assert!(merged.lookup("ACME_TOKEN").is_some());
        assert_eq!(merged.lookup("PGFOO").expect("matches").def.separator, ";");
        assert_eq!(
            merged
                .patterns
                .iter()
                .filter(|p| p.pattern == "PG*")
                .count(),
            1
        );
    }

    #[test]
    fn parse_list_separator_defaults_to_colon() {
        let c = Catalog::parse("[[var]]\nname = \"X_DIRS\"\nkind = \"list\"\n").expect("valid");
        assert_eq!(c.vars[0].separator, ":");
    }

    #[test]
    fn parse_rejects_bad_entries() {
        let cases = [
            "[[var]]\nname = \"A\"\nkind = \"blob\"\n",
            "[[var]]\nkind = \"scalar\"\n",
            "[[var]]\nname = \"A\"\npattern = \"A*\"\nkind = \"scalar\"\n",
            "[[var]]\nname = \"1BAD\"\nkind = \"scalar\"\n",
            "[[var]]\nname = \"A\"\nkind = \"list\"\nseparator = \"\"\n",
            "[[var]]\nname = \"A\"\nkind = \"scalar\"\ncolour = \"red\"\n",
            "not toml at all = = =",
        ];
        for text in cases {
            assert!(Catalog::parse(text).is_err(), "expected error for {text:?}");
        }
    }

    #[test]
    fn read_missing_file_is_not_an_error() {
        let path = std::env::temp_dir().join("bath-no-such-catalog-file.toml");
        assert_eq!(Catalog::read(&path).expect("missing file is fine"), None);
    }

    #[test]
    fn glob_match_cases() {
        assert!(glob_match("PG*", "PGHOST"));
        assert!(glob_match("PG*", "PG"));
        assert!(!glob_match("PG*", "XPG"));
        assert!(glob_match("*PATH", "MANPATH"));
        assert!(!glob_match("*PATH", "PATHS"));
        assert!(glob_match("TF_*_ARGS", "TF_CLI_ARGS"));
        assert!(!glob_match("A*A", "A"));
        assert!(glob_match("EXACT", "EXACT"));
        assert!(!glob_match("EXACT", "EXACTLY"));
    }
}
