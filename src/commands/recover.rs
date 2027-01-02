use anyhow::{Context, Result, bail};

use crate::commands::install::{Outcome, ensure_installed};
use crate::config::{ConfigFile, open_config_lock, reject_config_symlink};
use crate::git;
use crate::hooks;
use crate::logger::Logger;

pub fn run(logger: &dyn Logger, hook_name: &str, force: bool) -> Result<()> {
    hooks::ensure_valid(hook_name, force)?;

    let cwd = std::env::current_dir().context("failed to get current directory")?;
    let repo = git::discover(&cwd)?;
    let mut lock = open_config_lock(&repo.git_dir)?;
    let _guard = lock.write().context("failed to lock krok config")?;
    reject_config_symlink(&repo.git_dir)?;

    let file = ConfigFile::load(&repo.git_dir)?;
    if !file.config.hooks.contains_key(hook_name) {
        bail!(
            "nothing to recover — '{}' was never installed; use 'krok add' first",
            hook_name
        );
    }

    let message = match ensure_installed(logger, &repo, hook_name, file, false)? {
        Outcome::Unchanged => format!("hook '{hook_name}' is up to date"),
        Outcome::RestoredPermissions => format!("restored execute permissions for '{hook_name}'"),
        Outcome::Installed => format!("wrote wrapper for '{hook_name}'"),
        Outcome::Replaced => format!("replaced outdated krok wrapper for '{hook_name}'"),
        Outcome::Preserved => {
            format!("preserved foreign hook and wrote krok wrapper for '{hook_name}'")
        }
    };
    logger.info(&message);
    Ok(())
}
