//! Non-interactive profile edits behind the `list`, `show`, `set`, `unset` and `rm` commands.

use crate::config::{CustomVarDef, Entry, EnvProfile, VarKind};
use crate::db;
use crate::encryption;
use crate::envfile;
use crate::secrets::{self, Secrets};
use crate::tui::state::builtin_defs;
use anyhow::{bail, Result};
use rusqlite::Connection;
use std::io::IsTerminal;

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
        replace_var(profile, name, entries);
    }
}

/// Store each value in `secrets` and reference it from the profile with a secret entry.
pub fn set_secret_vars(
    profile: &mut EnvProfile,
    secrets: &mut Secrets,
    assignments: &[(String, String)],
) {
    for (name, value) in assignments {
        replace_var(profile, name, vec![Entry::Secret { name: name.clone() }]);
        secrets.insert(name.clone(), value.clone());
    }
    secrets::prune(secrets, profile);
}

/// Swap all entries of `name` for `entries` at the position of its first entry.
fn replace_var(profile: &mut EnvProfile, name: &str, entries: Vec<Entry>) {
    let position = profile
        .entries
        .iter()
        .position(|e| e.var_name() == name)
        .unwrap_or(profile.entries.len());
    profile.entries.retain(|e| e.var_name() != name);
    let position = position.min(profile.entries.len());
    profile.entries.splice(position..position, entries);
}

/// `NAME=VALUE`, or `NAME` alone to read the value from a hidden prompt or piped stdin.
pub fn secret_assignment(text: &str) -> Result<(String, String)> {
    if text.contains('=') {
        return parse_assignment(text);
    }
    let (name, _) = parse_assignment(&format!("{text}="))?;
    if std::io::stdin().is_terminal() {
        return Ok((
            name.clone(),
            rpassword::prompt_password(format!("{name}: "))?,
        ));
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok((name, line.trim_end_matches(['\r', '\n']).to_string()))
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

pub fn show(name: &str, reveal: bool) -> Result<()> {
    let conn = db::establish_connection()?;
    let profile = existing_profile(&conn, name)?;
    let defs = var_defs(&conn)?;
    let shown = match reveal {
        true => secrets::unlocked(&conn, &profile, encryption::configured)?,
        false => Secrets::new(),
    };
    envfile::format_revealed(&profile.entries, &shown, |n| {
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
    save(&conn, &profile)
}

/// Encrypt the values with the configured backend; decrypts the existing ones first.
pub fn set_secrets(name: &str, items: &[String]) -> Result<()> {
    let parsed = items
        .iter()
        .map(|i| secret_assignment(i))
        .collect::<Result<Vec<_>>>()?;
    let backend = encryption::configured()?;
    let conn = db::establish_connection()?;
    let mut profile = find_profile(&conn, name)?.unwrap_or_else(|| EnvProfile::new(name));
    let mut stored = secrets::load(&conn, name, backend.as_ref())?;
    set_secret_vars(&mut profile, &mut stored, &parsed);
    let ciphertext = secrets::seal(backend.as_ref(), &stored)?;
    let tx = conn.unchecked_transaction()?;
    db::save_profile(&tx, &profile)?;
    db::save_secrets(&tx, name, &ciphertext)?;
    tx.commit()?;
    Ok(())
}

/// Save the profile, dropping its encrypted secrets once no entry refers to them.
fn save(conn: &Connection, profile: &EnvProfile) -> Result<()> {
    db::save_profile(conn, profile)?;
    if !secrets::secret_names(profile).is_empty() {
        return Ok(());
    }
    db::delete_secrets(conn, &profile.name)
}

pub fn unset(name: &str, names: &[String]) -> Result<()> {
    let conn = db::establish_connection()?;
    let mut profile = existing_profile(&conn, name)?;
    unset_vars(&mut profile, names)?;
    save(&conn, &profile)
}

pub fn encryption_init(identity: Option<String>) -> Result<()> {
    let default = crate::tui::theme::config_dir()
        .map(|d| d.join("identity.txt"))
        .unwrap_or_else(|| encryption::expand_home("~/.config/bath/identity.txt"));
    let path = identity
        .map(|i| encryption::expand_home(&i))
        .unwrap_or(default);
    let section = encryption::init(&path)?;
    println!("encrypting to {}", section.recipients.join(", "));
    println!("identity {}", section.identity);
    Ok(())
}

pub fn remove(name: &str) -> Result<()> {
    let conn = db::establish_connection()?;
    existing_profile(&conn, name)?;
    db::delete_profile(&conn, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{generate_full_export, OperationMode};

    #[test]
    fn set_secret_vars_replaces_plain_value_with_secret_entry() {
        let mut profile = EnvProfile::new("p");
        let mut stored = Secrets::new();
        set_vars(
            &mut profile,
            &assignments(&[("A", "1"), ("KEY", "plain"), ("C", "3")]),
            &builtin_defs(),
        );
        set_secret_vars(
            &mut profile,
            &mut stored,
            &assignments(&[("KEY", "s3cret")]),
        );
        assert_eq!(
            profile.entries[1],
            Entry::Secret {
                name: "KEY".to_string()
            }
        );
        assert_eq!(stored.get("KEY").map(String::as_str), Some("s3cret"));
        assert_eq!(
            crate::export::generate_export(&profile, &stored, OperationMode::Replace),
            "export A=\"1\";\nexport KEY=\"s3cret\";\nexport C=\"3\";"
        );
    }

    #[test]
    fn set_secret_vars_drops_values_of_overwritten_secrets() {
        let mut profile = EnvProfile::new("p");
        let mut stored = Secrets::new();
        set_secret_vars(&mut profile, &mut stored, &assignments(&[("OLD", "x")]));
        set_vars(
            &mut profile,
            &assignments(&[("OLD", "plain")]),
            &builtin_defs(),
        );
        set_secret_vars(&mut profile, &mut stored, &assignments(&[("NEW", "y")]));
        assert_eq!(stored.keys().collect::<Vec<_>>(), vec!["NEW"]);
    }

    #[test]
    fn show_masks_secret_values() {
        let mut profile = EnvProfile::new("p");
        set_secret_vars(
            &mut profile,
            &mut Secrets::new(),
            &assignments(&[("KEY", "s3cret")]),
        );
        let lines = envfile::format(&profile.entries, |_| None);
        assert!(lines[0].ends_with(crate::config::SECRET_MASK));
        assert!(!lines[0].contains("s3cret"));
    }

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
