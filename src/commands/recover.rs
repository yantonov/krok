use anyhow::{Context, Result, bail};

use crate::commands::install::preserve_and_save;
use crate::config::{load_config, open_config_lock};
use crate::git;
use crate::hooks;
use crate::logger::Logger;
use crate::wrapper::{WrapperStatus, set_executable, wrapper_status, write_wrapper};

pub fn run(logger: &dyn Logger, hook_name: &str, force: bool) -> Result<()> {
    hooks::ensure_valid(hook_name, force)?;

    let cwd = std::env::current_dir().context("failed to get current directory")?;
    let repo = git::discover(&cwd)?;
    let mut lock = open_config_lock(&repo.git_dir)?;
    let _guard = lock.write().context("failed to lock krok config")?;

    let mut config = load_config(&repo.git_dir)?;
    if !config.hooks.contains_key(hook_name) {
        bail!(
            "nothing to recover — '{}' was never installed; use 'krok add' first",
            hook_name
        );
    }

    let hooks_dir = &repo.hooks_dir;
    std::fs::create_dir_all(hooks_dir).context("failed to create hooks directory")?;
    let hook_path = hooks_dir.join(hook_name);

    match wrapper_status(&hook_path, hook_name)? {
        WrapperStatus::Aligned => {
            if set_executable(&hook_path)? {
                logger.info(&format!("restored execute permissions for '{}'", hook_name));
            } else {
                logger.info(&format!("hook '{}' is up to date", hook_name));
            }
        }
        WrapperStatus::Missing => {
            write_wrapper(&hook_path, hook_name)?;
            logger.info(&format!("wrote wrapper for '{}'", hook_name));
        }
        WrapperStatus::DriftedKrok => {
            write_wrapper(&hook_path, hook_name)?;
            logger.info(&format!(
                "replaced outdated krok wrapper for '{}'",
                hook_name
            ));
        }
        WrapperStatus::DriftedForeign => {
            preserve_and_save(logger, &repo, hook_name, &mut config, false)?;
            write_wrapper(&hook_path, hook_name)?;
            logger.info(&format!(
                "preserved foreign hook and wrote krok wrapper for '{}'",
                hook_name
            ));
        }
    }

    Ok(())
}
