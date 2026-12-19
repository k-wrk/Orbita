use std::path::Path;

use anyhow::Result;

use crate::cli::ConfigCommands;
use crate::config_check;

/// `ob config show`: prints the resolved configuration, then fails if it is invalid.
pub fn config(cwd: &Path, command: ConfigCommands) -> Result<()> {
    match command {
        ConfigCommands::Show { json } => {
            let text = config_check::show(cwd, json)?;
            if json {
                print!("{text}");
            } else {
                print!("{}", crate::style::toml(&text));
            }
            config_check::enforce(cwd)
        }
    }
}
