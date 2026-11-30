//! Non-interactive profile edits behind the `list`, `show`, `set`, `unset` and `rm` commands.

use crate::config::{CustomVarDef, EnvProfile, VarKind};
use crate::db;
use crate::envfile;
use crate::tui::state::builtin_defs;
use anyhow::{bail, Result};
use rusqlite::Connection;

/// Split `NAME=VALUE` at the first `=`.
pub fn parse_assignment(text: &str) -> Result<(String, String)> {
    let Some((name, value)) = text.split_once('=') else {
        bail!("expected NAME=VALUE, got {text:?}");
    };
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_whitespace) {
        bail!("invalid variable name in {text:?}");
    }
    Ok((name.to_string(), value.to_string()))
}

/// Builtin definitions overridden by the user's custom ones.
pub fn var_defs(conn: &Connection) -> Result<Vec<CustomVarDef>> {
    let custom = db::load_custom_var_defs(conn)?;
    let builtin: Vec<CustomVarDef> = builtin_defs()
        .into_iter()
        .filter(|b| !custom.iter().any(|c| c.name == b.name))
        .collect();
    Ok(custom.into_iter().chain(builtin).collect())
}

/// The definition of `name`, or a scalar when none is known.
pub fn resolve(defs: &[CustomVarDef], name: &str) -> CustomVarDef {
    defs.iter()
        .find(|d| d.name == name)
        .cloned()
        .unwrap_or_else(|| CustomVarDef {
            name: name.to_string(),
            kind: VarKind::Scalar,
            separator: String::new(),
        })
}

/// Replace each variable's entries with `value`, keeping its position in the profile.
pub fn set_vars(profile: &mut EnvProfile, assignments: &[(String, String)], defs: &[CustomVarDef]) {
    for (name, value) in assignments {
        let def = resolve(defs, name);
        let entries: Vec<_> = envfile::split_value(value, &def)
            .into_iter()
            .map(|v| envfile::new_entry(&def, v))
            .collect();
        let position = profile
            .entries
            .iter()
            .position(|e| e.var_name() == name.as_str())
            .unwrap_or(profile.entries.len());
        profile.entries.retain(|e| e.var_name() != name.as_str());
        let position = position.min(profile.entries.len());
        profile.entries.splice(position..position, entries);
    }
}

/// Remove every entry of the given variables; errors if one is not in the profile.
pub fn unset_vars(profile: &mut EnvProfile, names: &[String]) -> Result<()> {
    let missing: Vec<&str> = names
        .iter()
        .filter(|n| !profile.entries.iter().any(|e| e.var_name() == n.as_str()))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        bail!("not set in {}: {}", profile.name, missing.join(", "));
    }
    profile
        .entries
        .retain(|e| !names.iter().any(|n| e.var_name() == n.as_str()));
    Ok(())
}

pub fn find_profile(conn: &Connection, name: &str) -> Result<Option<EnvProfile>> {
    Ok(db::load_all_profiles(conn)?
        .into_iter()
        .find(|p| p.name == name))
}

fn existing_profile(conn: &Connection, name: &str) -> Result<EnvProfile> {
    let Some(profile) = find_profile(conn, name)? else {
        bail!("profile not found: {name}");
    };
    Ok(profile)
}

pub fn list() -> Result<()> {
    let conn = db::establish_connection()?;
    let mut names: Vec<String> = db::load_all_profiles(&conn)?
        .into_iter()
        .map(|p| p.name)
        .collect();
    names.sort();
    names.iter().for_each(|n| println!("{n}"));
    Ok(())
}

pub fn show(name: &str) -> Result<()> {
    let conn = db::establish_connection()?;
    let profile = existing_profile(&conn, name)?;
    let defs = var_defs(&conn)?;
    envfile::format(&profile.entries, |n| {
        defs.iter().find(|d| d.name == n).cloned()
    })
    .iter()
    .for_each(|line| println!("{line}"));
    Ok(())
}

pub fn set(name: &str, assignments: &[String]) -> Result<()> {
    let parsed = assignments
        .iter()
        .map(|a| parse_assignment(a))
        .collect::<Result<Vec<_>>>()?;
    let conn = db::establish_connection()?;
    let mut profile = find_profile(&conn, name)?.unwrap_or_else(|| EnvProfile::new(name));
    set_vars(&mut profile, &parsed, &var_defs(&conn)?);
    db::save_profile(&conn, &profile)
}

pub fn unset(name: &str, names: &[String]) -> Result<()> {
    let conn = db::establish_connection()?;
    let mut profile = existing_profile(&conn, name)?;
    unset_vars(&mut profile, names)?;
    db::save_profile(&conn, &profile)
}

pub fn remove(name: &str) -> Result<()> {
    let conn = db::establish_connection()?;
    existing_profile(&conn, name)?;
    db::delete_profile(&conn, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Entry;
    use crate::export::{generate_full_export, OperationMode};

    fn assignments(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn parse_assignment_splits_at_first_equals() -> Result<()> {
        assert_eq!(
            parse_assignment("URL=https://x?a=b")?,
            ("URL".to_string(), "https://x?a=b".to_string())
        );
        assert_eq!(
            parse_assignment("EMPTY=")?,
            ("EMPTY".to_string(), String::new())
        );
        assert!(parse_assignment("NOVALUE").is_err());
        assert!(parse_assignment("=x").is_err());
        assert!(parse_assignment("A B=x").is_err());
        Ok(())
    }

    #[test]
    fn set_vars_adds_unknown_names_as_scalars() {
        let mut profile = EnvProfile::new("verda");
        set_vars(
            &mut profile,
            &assignments(&[
                ("AWS_ACCESS_KEY_ID", "$AWS_VERDA_KEY_ID"),
                ("AWS_REGION", "us-east-1"),
            ]),
            &builtin_defs(),
        );
        assert_eq!(
            generate_full_export(&profile, OperationMode::Replace),
            "export AWS_ACCESS_KEY_ID=\"$AWS_VERDA_KEY_ID\";\nexport AWS_REGION=\"us-east-1\";"
        );
    }

    #[test]
    fn set_vars_replaces_value_in_place() {
        let mut profile = EnvProfile::new("p");
        let defs = builtin_defs();
        set_vars(
            &mut profile,
            &assignments(&[("A", "1"), ("B", "2"), ("C", "3")]),
            &defs,
        );
        set_vars(&mut profile, &assignments(&[("B", "two")]), &defs);
        assert_eq!(
            generate_full_export(&profile, OperationMode::Replace),
            "export A=\"1\";\nexport B=\"two\";\nexport C=\"3\";"
        );
    }

    #[test]
    fn set_vars_splits_list_vars_into_parts() {
        let mut profile = EnvProfile::new("p");
        set_vars(
            &mut profile,
            &assignments(&[("PATH", "/a:/b")]),
            &builtin_defs(),
        );
        assert_eq!(profile.entries.len(), 2);
        assert!(matches!(&profile.entries[0], Entry::Path(p) if p.path == "/a"));
    }

    #[test]
    fn unset_vars_removes_all_parts_and_rejects_missing_names() -> Result<()> {
        let mut profile = EnvProfile::new("p");
        set_vars(
            &mut profile,
            &assignments(&[("PATH", "/a:/b"), ("X", "1")]),
            &builtin_defs(),
        );
        assert!(unset_vars(&mut profile, &["NOPE".to_string()]).is_err());
        assert_eq!(profile.entries.len(), 3);
        unset_vars(&mut profile, &["PATH".to_string()])?;
        assert_eq!(
            generate_full_export(&profile, OperationMode::Replace),
            "export X=\"1\";"
        );
        Ok(())
    }

    #[test]
    fn var_defs_prefers_custom_over_builtin() -> Result<()> {
        let conn = Connection::open_in_memory()?;
        db::initialize_db(&conn)?;
        db::save_custom_var_def(
            &conn,
            &CustomVarDef {
                name: "PATH".to_string(),
                kind: VarKind::List,
                separator: ";".to_string(),
            },
        )?;
        assert_eq!(resolve(&var_defs(&conn)?, "PATH").separator, ";");
        assert_eq!(resolve(&var_defs(&conn)?, "OTHER").kind, VarKind::Scalar);
        Ok(())
    }
}
