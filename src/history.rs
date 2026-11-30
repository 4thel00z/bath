//! Changes to variable definitions: how a def change rewrites the entries a
//! profile stores, and the records kept so a change can be undone.

use crate::config::{CustomVarDef, Entry, EnvProfile, VarKind};
use crate::envfile::{entry_value, kind_label, split_value};
use crate::export::{generate_full_export, join_separator, OperationMode};
use serde::{Deserialize, Serialize};

/// The entries one profile stores for the changed var, before and after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileChange {
    pub profile: String,
    pub before: Vec<Entry>,
    pub after: Vec<Entry>,
}

/// One applied (or planned) change to a definition. `before` is None for an
/// added def, `after` is None for a deleted one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub id: Option<i64>,
    pub at: i64,
    pub before: Option<CustomVarDef>,
    pub after: Option<CustomVarDef>,
    pub profiles: Vec<ProfileChange>,
}

/// Export lines one profile loses and gains through a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportDiff {
    pub profile: String,
    pub removed: Vec<String>,
    pub added: Vec<String>,
}

fn is_custom(entry: &Entry, name: &str) -> bool {
    matches!(
        entry,
        Entry::CustomScalar { name: n, .. } | Entry::CustomPart { name: n, .. } if n == name
    )
}

/// The entries `entries` stores for `name`, in order.
pub fn var_entries(entries: &[Entry], name: &str) -> Vec<Entry> {
    entries
        .iter()
        .filter(|e| is_custom(e, name))
        .cloned()
        .collect()
}

/// `entries` with the entries of `name` replaced by `parts`, placed where the
/// first old entry was (appended when there was none).
pub fn replace_var(entries: &[Entry], name: &str, parts: &[Entry]) -> Vec<Entry> {
    let Some(first) = entries.iter().position(|e| is_custom(e, name)) else {
        return entries.iter().chain(parts).cloned().collect();
    };
    let mut out: Vec<Entry> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        if i == first {
            out.extend(parts.iter().cloned());
        }
        if is_custom(e, name) {
            continue;
        }
        out.push(e.clone());
    }
    out
}

/// A single value splits on the list separator, as the env tab would split
/// it; list parts keep their value.
fn list_values(entry: &Entry, def: &CustomVarDef) -> Vec<String> {
    if let Entry::CustomScalar { value, .. } = entry {
        return split_value(value, def);
    }
    vec![entry_value(entry)]
}

/// The entries `parts` become under `def`: list parts take its separator, a
/// single joins the old parts into one value.
pub fn rewrite_parts(parts: &[Entry], def: &CustomVarDef) -> Vec<Entry> {
    if parts.is_empty() {
        return Vec::new();
    }
    if def.kind == VarKind::List {
        return parts
            .iter()
            .flat_map(|p| list_values(p, def))
            .map(|value| Entry::CustomPart {
                name: def.name.clone(),
                value,
                separator: def.separator.clone(),
            })
            .collect();
    }
    let separator = join_separator(parts, " ");
    let value = parts
        .iter()
        .map(entry_value)
        .collect::<Vec<_>>()
        .join(&separator);
    vec![Entry::CustomScalar {
        name: def.name.clone(),
        value,
    }]
}

impl Change {
    /// The change that takes `profiles` from `before` to `after`. Only a def
    /// kept under the same name rewrites entries; renames and deletes are
    /// refused while a profile uses the var.
    pub fn plan(
        before: Option<CustomVarDef>,
        after: Option<CustomVarDef>,
        profiles: &[EnvProfile],
        at: i64,
    ) -> Change {
        let rewrites = match (&before, &after) {
            (Some(b), Some(a)) if b.name == a.name => Some(a.clone()),
            _ => None,
        };
        let profiles = rewrites
            .map(|def| {
                profiles
                    .iter()
                    .map(|p| {
                        let before = var_entries(&p.entries, &def.name);
                        ProfileChange {
                            profile: p.name.clone(),
                            after: rewrite_parts(&before, &def),
                            before,
                        }
                    })
                    .filter(|c| c.before != c.after)
                    .collect()
            })
            .unwrap_or_default();
        Change {
            id: None,
            at,
            before,
            after,
            profiles,
        }
    }

    /// The change that undoes this one.
    pub fn reverse(&self, at: i64) -> Change {
        Change {
            id: None,
            at,
            before: self.after.clone(),
            after: self.before.clone(),
            profiles: self
                .profiles
                .iter()
                .map(|p| ProfileChange {
                    profile: p.profile.clone(),
                    before: p.after.clone(),
                    after: p.before.clone(),
                })
                .collect(),
        }
    }

    pub fn name(&self) -> &str {
        self.after
            .as_ref()
            .or(self.before.as_ref())
            .map(|d| d.name.as_str())
            .unwrap_or("")
    }

    pub fn summary(&self) -> String {
        match (&self.before, &self.after) {
            (None, Some(a)) => format!("{} added", a.name),
            (Some(b), None) => format!("{} deleted", b.name),
            (Some(b), Some(a)) if b.name != a.name => format!("{} renamed to {}", b.name, a.name),
            (Some(b), Some(a)) => format!("{} {} → {}", a.name, kind_label(b), kind_label(a)),
            (None, None) => String::new(),
        }
    }

    /// Profiles whose stored entries for the var no longer match what this
    /// change expects to find, so applying it would overwrite later edits.
    pub fn stale(&self, profiles: &[EnvProfile]) -> Vec<String> {
        self.profiles
            .iter()
            .filter(|c| {
                profiles
                    .iter()
                    .find(|p| p.name == c.profile)
                    .is_none_or(|p| var_entries(&p.entries, self.name()) != c.before)
            })
            .map(|c| c.profile.clone())
            .collect()
    }

    /// The export lines each profile loses and gains, computed from the same
    /// entries applying the change writes.
    pub fn export_diffs(&self, profiles: &[EnvProfile], mode: OperationMode) -> Vec<ExportDiff> {
        self.profiles
            .iter()
            .filter_map(|c| {
                let profile = profiles.iter().find(|p| p.name == c.profile)?;
                let after = EnvProfile {
                    name: profile.name.clone(),
                    entries: replace_var(&profile.entries, self.name(), &c.after),
                };
                let before = generate_full_export(profile, mode);
                let after = generate_full_export(&after, mode);
                let before: Vec<&str> = before.lines().collect();
                let after: Vec<&str> = after.lines().collect();
                Some(ExportDiff {
                    profile: c.profile.clone(),
                    removed: before
                        .iter()
                        .filter(|l| !after.contains(l))
                        .map(|l| l.to_string())
                        .collect(),
                    added: after
                        .iter()
                        .filter(|l| !before.contains(l))
                        .map(|l| l.to_string())
                        .collect(),
                })
            })
            .collect()
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

/// Short age of a timestamp: `now`, `5m`, `3h`, `2d`.
pub fn age(at: i64, now: i64) -> String {
    let secs = (now - at).max(0);
    if secs < 60 {
        return "now".to_string();
    }
    if secs < 3600 {
        return format!("{}m", secs / 60);
    }
    if secs < 86_400 {
        return format!("{}h", secs / 3600);
    }
    format!("{}d", secs / 86_400)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(name: &str, value: &str, separator: &str) -> Entry {
        Entry::CustomPart {
            name: name.into(),
            value: value.into(),
            separator: separator.into(),
        }
    }

    fn def(name: &str, kind: VarKind, separator: &str) -> CustomVarDef {
        CustomVarDef {
            name: name.into(),
            kind,
            separator: separator.into(),
        }
    }

    #[test]
    fn def_change_leaves_secret_entries_alone() {
        let secret = Entry::Secret {
            name: "TOKEN".into(),
        };
        let profiles = vec![profile("work", vec![secret.clone()])];
        let change = Change::plan(
            Some(def("TOKEN", VarKind::Scalar, "")),
            Some(def("TOKEN", VarKind::List, ",")),
            &profiles,
            0,
        );
        assert!(change.profiles.is_empty());
        assert_eq!(
            replace_var(&profiles[0].entries, "TOKEN", &[]),
            vec![secret]
        );
    }

    fn profile(name: &str, entries: Vec<Entry>) -> EnvProfile {
        EnvProfile {
            name: name.into(),
            entries,
        }
    }

    #[test]
    fn separator_change_rewrites_every_part() {
        let parts = vec![part("A", "a", ","), part("A", "b", ",")];
        let out = rewrite_parts(&parts, &def("A", VarKind::List, " "));
        assert_eq!(out, vec![part("A", "a", " "), part("A", "b", " ")]);
    }

    #[test]
    fn list_to_single_joins_with_the_old_separator() {
        let parts = vec![part("A", "a", ","), part("A", "b", ",")];
        let out = rewrite_parts(&parts, &def("A", VarKind::Scalar, ""));
        assert_eq!(
            out,
            vec![Entry::CustomScalar {
                name: "A".into(),
                value: "a,b".into()
            }]
        );
    }

    #[test]
    fn single_to_list_splits_on_the_new_separator() {
        let single = vec![Entry::CustomScalar {
            name: "A".into(),
            value: "a,b".into(),
        }];
        let out = rewrite_parts(&single, &def("A", VarKind::List, ","));
        assert_eq!(out, vec![part("A", "a", ","), part("A", "b", ",")]);
    }

    #[test]
    fn replace_var_keeps_position_of_the_first_part() {
        let entries = vec![
            Entry::CC("clang".into()),
            part("A", "a", ","),
            Entry::AR("ar".into()),
            part("A", "b", ","),
        ];
        let single = vec![Entry::CustomScalar {
            name: "A".into(),
            value: "a,b".into(),
        }];
        let out = replace_var(&entries, "A", &single);
        assert_eq!(
            out,
            vec![
                Entry::CC("clang".into()),
                single[0].clone(),
                Entry::AR("ar".into())
            ]
        );
        assert_eq!(replace_var(&out, "A", &[]).len(), 2);
        assert_eq!(replace_var(&[part("A", "a", ",")], "A", &single), single);
    }

    #[test]
    fn plan_lists_only_profiles_that_change() {
        let profiles = vec![
            profile("work", vec![part("A", "a", ","), part("A", "b", ",")]),
            profile("home", vec![Entry::CC("cc".into())]),
        ];
        let change = Change::plan(
            Some(def("A", VarKind::List, ",")),
            Some(def("A", VarKind::List, " ")),
            &profiles,
            0,
        );
        assert_eq!(change.profiles.len(), 1);
        assert_eq!(change.summary(), "A list ',' → list ' '");
        let diffs = change.export_diffs(&profiles, OperationMode::Replace);
        assert_eq!(diffs[0].removed, vec![r#"export A="a,b";"#.to_string()]);
        assert_eq!(diffs[0].added, vec![r#"export A="a b";"#.to_string()]);
    }

    #[test]
    fn reverse_restores_parts_and_stale_detects_later_edits() {
        let mut profiles = vec![profile(
            "work",
            vec![part("A", "a", ","), part("A", "b", ",")],
        )];
        let change = Change::plan(
            Some(def("A", VarKind::List, ",")),
            Some(def("A", VarKind::Scalar, "")),
            &profiles,
            0,
        );
        profiles[0].entries = change.profiles[0].after.clone();
        let undo = change.reverse(1);
        assert!(undo.stale(&profiles).is_empty());
        assert_eq!(
            undo.profiles[0].after,
            vec![part("A", "a", ","), part("A", "b", ",")]
        );
        profiles[0].entries = vec![Entry::CustomScalar {
            name: "A".into(),
            value: "edited".into(),
        }];
        assert_eq!(undo.stale(&profiles), vec!["work".to_string()]);
    }

    #[test]
    fn age_buckets() {
        assert_eq!(age(0, 30), "now");
        assert_eq!(age(0, 300), "5m");
        assert_eq!(age(0, 7200), "2h");
        assert_eq!(age(0, 200_000), "2d");
    }
}
