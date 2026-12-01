// src/main.rs

use anyhow::Result;
use clap::{Parser, Subcommand};

mod catalog;
mod config;
mod db;
mod encryption;
mod envfile;
mod export;
mod history;
mod listfiles;
mod profiles;
mod secrets;
mod tui;
mod tui_app;

#[derive(Parser, Debug)]
#[command(name = "bath", version, about = "Manage environment variable profiles")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Export a profile as export commands (which you can eval in your shell)
    Export {
        /// Profile name to export. If omitted, an interactive view lets you select one.
        profile: Option<String>,

        /// Operation mode: prepend, append, or replace (default is prepend)
        #[arg(
            short,
            long,
            default_value = "prepend",
            value_parser = ["prepend", "append", "replace"]
        )]
        mode: String,
    },
    /// List profile names
    List,
    /// Print a profile's variables
    Show {
        profile: String,
        /// Decrypt and print the secrets instead of ••••
        #[arg(long)]
        reveal: bool,
    },
    /// Set variables in a profile, creating it if needed. `$VAR` in a value expands at eval time.
    Set {
        profile: String,
        /// Encrypt the values. `NAME` without `=VALUE` asks for the value at a hidden prompt.
        #[arg(long)]
        secret: bool,
        #[arg(required = true, value_name = "NAME=VALUE")]
        assignments: Vec<String>,
    },
    /// Configure encryption for secrets
    #[command(subcommand)]
    Encryption(EncryptionCommand),
    /// Remove variables from a profile
    Unset {
        profile: String,
        #[arg(required = true, value_name = "NAME")]
        names: Vec<String>,
    },
    /// Delete a profile
    Rm { profile: String },
}

#[derive(Subcommand, Debug)]
enum EncryptionCommand {
    /// Use an age identity file for secrets. Without one, creates a Secure Enclave
    /// identity unlocked by Touch ID (needs `age-plugin-se`).
    Init {
        /// Identity file to use or create (default: ~/.config/bath/identity.txt)
        #[arg(long)]
        identity: Option<String>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Some(Commands::Export { profile, mode }) => {
            let op_mode = match mode.as_str() {
                "prepend" => export::OperationMode::Prepend,
                "append" => export::OperationMode::Append,
                "replace" => export::OperationMode::Replace,
                _ => export::OperationMode::Prepend, // fallback
            };
            if let Some(profile_name) = profile {
                export::export_profile(&profile_name, op_mode)?;
            } else {
                // Launch interactive export selection if no profile was provided.
                export::interactive_export(op_mode)?;
            }
        }
        Some(Commands::List) => profiles::list()?,
        Some(Commands::Show { profile, reveal }) => profiles::show(&profile, reveal)?,
        Some(Commands::Set {
            profile,
            secret: false,
            assignments,
        }) => profiles::set(&profile, &assignments)?,
        Some(Commands::Set {
            profile,
            secret: true,
            assignments,
        }) => profiles::set_secrets(&profile, &assignments)?,
        Some(Commands::Encryption(EncryptionCommand::Init { identity })) => {
            profiles::encryption_init(identity)?
        }
        Some(Commands::Unset { profile, names }) => profiles::unset(&profile, &names)?,
        Some(Commands::Rm { profile }) => profiles::remove(&profile)?,
        None => {
            // If no subcommand is provided, run the interactive TUI.
            tui_app::run()?;
        }
    }

    Ok(())
}
