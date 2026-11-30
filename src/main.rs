// src/main.rs

use anyhow::Result;
use clap::{Parser, Subcommand};

mod catalog;
mod config;
mod db;
mod envfile;
mod export;
mod history;
mod listfiles;
mod profiles;
mod tui;
mod tui_app;

#[derive(Parser, Debug)]
#[command(name = "bath", about = "Manage environment variable profiles")]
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
    Show { profile: String },
    /// Set variables in a profile, creating it if needed. `$VAR` in a value expands at eval time.
    Set {
        profile: String,
        #[arg(required = true, value_name = "NAME=VALUE")]
        assignments: Vec<String>,
    },
    /// Remove variables from a profile
    Unset {
        profile: String,
        #[arg(required = true, value_name = "NAME")]
        names: Vec<String>,
    },
    /// Delete a profile
    Rm { profile: String },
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
        Some(Commands::Show { profile }) => profiles::show(&profile)?,
        Some(Commands::Set {
            profile,
            assignments,
        }) => profiles::set(&profile, &assignments)?,
        Some(Commands::Unset { profile, names }) => profiles::unset(&profile, &names)?,
        Some(Commands::Rm { profile }) => profiles::remove(&profile)?,
        None => {
            // If no subcommand is provided, run the interactive TUI.
            tui_app::run()?;
        }
    }

    Ok(())
}
