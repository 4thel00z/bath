//! A profile's secret values: one encrypted JSON map per profile, referenced by `Entry::Secret`.

use crate::config::{Entry, EnvProfile};
use crate::db;
use crate::encryption::Backend;
use anyhow::{bail, Result};
use rusqlite::Connection;
use std::collections::BTreeMap;

pub type Secrets = BTreeMap<String, String>;

pub fn seal(backend: &dyn Backend, secrets: &Secrets) -> Result<Vec<u8>> {
    backend.encrypt(&serde_json::to_vec(secrets)?)
}

pub fn open(backend: &dyn Backend, ciphertext: &[u8]) -> Result<Secrets> {
    Ok(serde_json::from_slice(&backend.decrypt(ciphertext)?)?)
}

pub fn secret_names(profile: &EnvProfile) -> Vec<String> {
    profile
        .entries
        .iter()
        .filter(|e| matches!(e, Entry::Secret { .. }))
        .map(|e| e.var_name().into_owned())
        .collect()
}

/// `profile` with every secret entry replaced by its plaintext value.
pub fn reveal(profile: &EnvProfile, secrets: &Secrets) -> Result<EnvProfile> {
    let entries = profile
        .entries
        .iter()
        .map(|e| {
            let Entry::Secret { name } = e else {
                return Ok(e.clone());
            };
            let Some(value) = secrets.get(name) else {
                bail!(
                    "secret {name} of profile {} has no stored value",
                    profile.name
                );
            };
            Ok(Entry::CustomScalar {
                name: name.clone(),
                value: value.clone(),
            })
        })
        .collect::<Result<_>>()?;
    Ok(EnvProfile {
        name: profile.name.clone(),
        entries,
    })
}

/// The stored secrets of `profile`, decrypting only when it has any.
pub fn load(conn: &Connection, profile: &str, backend: &dyn Backend) -> Result<Secrets> {
    let Some(ciphertext) = db::load_secrets(conn, profile)? else {
        return Ok(Secrets::new());
    };
    open(backend, &ciphertext)
}

/// `profile` ready for export; prompts the backend only when it holds secrets.
pub fn revealed(conn: &Connection, profile: &EnvProfile) -> Result<EnvProfile> {
    if secret_names(profile).is_empty() {
        return Ok(profile.clone());
    }
    let backend = crate::encryption::configured()?;
    reveal(profile, &load(conn, &profile.name, backend.as_ref())?)
}

/// Drop values no secret entry refers to any more.
pub fn prune(secrets: &mut Secrets, profile: &EnvProfile) {
    let names = secret_names(profile);
    secrets.retain(|k, _| names.contains(k));
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Reversed;

    impl Backend for Reversed {
        fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
            Ok(plaintext.iter().rev().copied().collect())
        }
        fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>> {
            self.encrypt(ciphertext)
        }
    }

    fn profile() -> EnvProfile {
        EnvProfile {
            name: "p".to_string(),
            entries: vec![
                Entry::CustomScalar {
                    name: "REGION".to_string(),
                    value: "eu".to_string(),
                },
                Entry::Secret {
                    name: "TOKEN".to_string(),
                },
            ],
        }
    }

    #[test]
    fn reveal_substitutes_secret_values_in_place() -> Result<()> {
        let secrets = Secrets::from([("TOKEN".to_string(), "s3cret".to_string())]);
        let out = reveal(&profile(), &secrets)?;
        assert_eq!(
            out.entries[1],
            Entry::CustomScalar {
                name: "TOKEN".to_string(),
                value: "s3cret".to_string()
            }
        );
        Ok(())
    }

    #[test]
    fn reveal_fails_when_a_value_is_missing() {
        assert!(reveal(&profile(), &Secrets::new()).is_err());
    }

    #[test]
    fn seal_and_open_roundtrip_through_backend() -> Result<()> {
        let secrets = Secrets::from([("TOKEN".to_string(), "s3cret".to_string())]);
        assert_eq!(open(&Reversed, &seal(&Reversed, &secrets)?)?, secrets);
        Ok(())
    }

    #[test]
    fn prune_keeps_only_referenced_names() {
        let mut secrets = Secrets::from([
            ("TOKEN".to_string(), "a".to_string()),
            ("OLD".to_string(), "b".to_string()),
        ]);
        prune(&mut secrets, &profile());
        assert_eq!(secrets.keys().collect::<Vec<_>>(), vec!["TOKEN"]);
    }

    #[test]
    fn load_without_stored_secrets_does_not_call_backend() -> Result<()> {
        struct Failing;
        impl Backend for Failing {
            fn encrypt(&self, _: &[u8]) -> Result<Vec<u8>> {
                bail!("unexpected")
            }
            fn decrypt(&self, _: &[u8]) -> Result<Vec<u8>> {
                bail!("unexpected")
            }
        }
        let conn = Connection::open_in_memory()?;
        db::initialize_db(&conn)?;
        assert!(load(&conn, "p", &Failing)?.is_empty());
        Ok(())
    }

    #[test]
    fn db_secrets_follow_rename_copy_and_delete() -> Result<()> {
        let conn = Connection::open_in_memory()?;
        db::initialize_db(&conn)?;
        db::save_profile(&conn, &profile())?;
        db::save_secrets(&conn, "p", b"blob")?;
        db::rename_profile(&conn, "p", "q")?;
        assert_eq!(db::load_secrets(&conn, "q")?, Some(b"blob".to_vec()));
        db::copy_secrets(&conn, "q", "r")?;
        assert_eq!(db::load_secrets(&conn, "r")?, Some(b"blob".to_vec()));
        db::delete_profile(&conn, "q")?;
        assert_eq!(db::load_secrets(&conn, "q")?, None);
        Ok(())
    }
}
