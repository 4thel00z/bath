//! Encryption backends for profile secrets, selected by `[encryption]` in config.toml.

use age::cli_common::UiCallbacks;
use age::plugin::{Recipient as PluginRecipient, RecipientPluginV1};
use age::{Decryptor, Encryptor, Identity, IdentityFile, Recipient};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EncryptionSection {
    pub backend: String,
    pub recipients: Vec<String>,
    pub identity: String,
}

pub trait Backend {
    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>>;
    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>>;
}

/// age encryption to recipients, decryption with an identity file. Plugin
/// identities such as `age-plugin-se` prompt for Touch ID on decrypt.
pub struct AgeBackend {
    pub recipients: Vec<String>,
    pub identity: PathBuf,
}

impl Backend for AgeBackend {
    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        let native: Vec<age::x25519::Recipient> = self
            .recipients
            .iter()
            .filter_map(|r| age::x25519::Recipient::from_str(r).ok())
            .collect();
        let plugin: Vec<PluginRecipient> = self
            .recipients
            .iter()
            .filter(|r| age::x25519::Recipient::from_str(r).is_err())
            .map(|r| {
                PluginRecipient::from_str(r)
                    .map_err(|e| anyhow::anyhow!("invalid recipient {r}: {e}"))
            })
            .collect::<Result<_>>()?;
        let mut plugin_names: Vec<&str> = plugin.iter().map(PluginRecipient::plugin).collect();
        plugin_names.sort();
        plugin_names.dedup();
        let plugins: Vec<RecipientPluginV1<UiCallbacks>> = plugin_names
            .iter()
            .map(|name| {
                RecipientPluginV1::new(name, &plugin, &[], UiCallbacks)
                    .with_context(|| format!("age-plugin-{name} not found in PATH"))
            })
            .collect::<Result<_>>()?;
        let recipients: Vec<&dyn Recipient> = native
            .iter()
            .map(|r| r as &dyn Recipient)
            .chain(plugins.iter().map(|p| p as &dyn Recipient))
            .collect();
        if recipients.is_empty() {
            bail!("no encryption recipients configured");
        }
        let encryptor = Encryptor::with_recipients(recipients.into_iter())?;
        let mut out = Vec::new();
        let mut writer = encryptor.wrap_output(&mut out)?;
        writer.write_all(plaintext)?;
        writer.finish()?;
        Ok(out)
    }

    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>> {
        let path = self.identity.to_string_lossy().into_owned();
        let identities = IdentityFile::from_file(path)
            .with_context(|| format!("read identity {}", self.identity.display()))?
            .with_callbacks(UiCallbacks)
            .into_identities()?;
        let decryptor = Decryptor::new_buffered(ciphertext)?;
        let mut reader =
            decryptor.decrypt(identities.iter().map(|i| i.as_ref() as &dyn Identity))?;
        let mut plaintext = Vec::new();
        reader.read_to_end(&mut plaintext)?;
        Ok(plaintext)
    }
}

/// `~/` expanded against `$HOME`.
pub fn expand_home(path: &str) -> PathBuf {
    let Some(rest) = path.strip_prefix("~/") else {
        return PathBuf::from(path);
    };
    let Ok(home) = std::env::var("HOME") else {
        return PathBuf::from(path);
    };
    Path::new(&home).join(rest)
}

/// `path` with a leading `$HOME` written as `~`.
pub fn contract_home(path: &Path) -> String {
    let text = path.to_string_lossy().into_owned();
    let Ok(home) = std::env::var("HOME") else {
        return text;
    };
    let Ok(rest) = path.strip_prefix(&home) else {
        return text;
    };
    format!("~/{}", rest.to_string_lossy())
}

pub fn backend(section: &EncryptionSection) -> Result<Box<dyn Backend>> {
    if section.backend != "age" {
        bail!("unknown encryption backend: {}", section.backend);
    }
    Ok(Box::new(AgeBackend {
        recipients: section.recipients.clone(),
        identity: expand_home(&section.identity),
    }))
}

/// The backend from config.toml.
pub fn configured() -> Result<Box<dyn Backend>> {
    require(crate::tui::theme::load_config()?.encryption.as_ref())
}

/// The backend of `section`, or an error telling how to set one up.
pub fn require(section: Option<&EncryptionSection>) -> Result<Box<dyn Backend>> {
    let Some(section) = section else {
        bail!("encryption is not set up; run `bath encryption init`");
    };
    backend(section)
}

/// Recipients listed as `# public key: <recipient>` in an identity file.
pub fn identity_recipients(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("# public key:"))
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect()
}

/// Generate a Secure Enclave identity guarded by Touch ID (falling back to the
/// login password) with `age-plugin-se`.
pub fn generate_secure_enclave_identity(path: &Path) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let status = std::process::Command::new("age-plugin-se")
        .args(["keygen", "--access-control=any-biometry-or-passcode", "-o"])
        .arg(path)
        .status()
        .context("run age-plugin-se (install it with `brew install age-plugin-se`)")?;
    if !status.success() {
        bail!("age-plugin-se keygen failed: {status}");
    }
    Ok(())
}

/// Write `[encryption]` for `identity`, generating a Secure Enclave identity
/// when the file does not exist yet.
pub fn init(identity: &Path) -> Result<EncryptionSection> {
    if !identity.exists() {
        generate_secure_enclave_identity(identity)?;
    }
    let text = std::fs::read_to_string(identity)
        .with_context(|| format!("read identity {}", identity.display()))?;
    let recipients = identity_recipients(&text);
    if recipients.is_empty() {
        bail!(
            "no `# public key:` line in {}; add the recipient to config.toml by hand",
            identity.display()
        );
    }
    let section = EncryptionSection {
        backend: "age".to_string(),
        recipients,
        identity: contract_home(identity),
    };
    let mut config = crate::tui::theme::load_config()?;
    config.encryption = Some(section.clone());
    crate::tui::theme::save_config(&config)?;
    Ok(section)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use age::secrecy::ExposeSecret;

    /// An age section with a fresh x25519 identity stored in `dir`.
    pub fn x25519_section(dir: &Path) -> Result<EncryptionSection> {
        let backend = x25519_backend(dir)?;
        Ok(EncryptionSection {
            backend: "age".to_string(),
            recipients: backend.recipients,
            identity: backend.identity.to_string_lossy().into_owned(),
        })
    }

    fn x25519_backend(dir: &Path) -> Result<AgeBackend> {
        let identity = age::x25519::Identity::generate();
        let recipient = identity.to_public().to_string();
        let path = dir.join("identity.txt");
        std::fs::write(
            &path,
            format!(
                "# public key: {recipient}\n{}\n",
                identity.to_string().expose_secret()
            ),
        )?;
        Ok(AgeBackend {
            recipients: vec![recipient],
            identity: path,
        })
    }

    pub fn temp_dir(name: &str) -> Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!("bath-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    #[test]
    fn age_backend_roundtrips_with_x25519_identity() -> Result<()> {
        let backend = x25519_backend(&temp_dir("roundtrip")?)?;
        let ciphertext = backend.encrypt(b"hunter2")?;
        assert!(!ciphertext.windows(7).any(|w| w == b"hunter2"));
        assert_eq!(backend.decrypt(&ciphertext)?, b"hunter2");
        Ok(())
    }

    #[test]
    fn age_backend_rejects_empty_and_invalid_recipients() -> Result<()> {
        let mut backend = x25519_backend(&temp_dir("invalid")?)?;
        backend.recipients = vec![];
        assert!(backend.encrypt(b"x").is_err());
        backend.recipients = vec!["nonsense".to_string()];
        assert!(backend.encrypt(b"x").is_err());
        Ok(())
    }

    #[test]
    fn identity_recipients_reads_public_key_comments() {
        let text = "# created: now\n# public key: age1se1abc\nAGE-PLUGIN-SE-1XYZ\n";
        assert_eq!(identity_recipients(text), vec!["age1se1abc".to_string()]);
    }

    #[test]
    fn expand_home_only_rewrites_tilde_prefix() {
        assert_eq!(expand_home("/abs/x"), PathBuf::from("/abs/x"));
        assert!(!expand_home("~/x").starts_with("~"));
    }

    #[test]
    fn contract_home_reverses_expand_home() {
        assert_eq!(contract_home(&expand_home("~/a/b.txt")), "~/a/b.txt");
        assert_eq!(contract_home(Path::new("/elsewhere/x")), "/elsewhere/x");
    }
}
