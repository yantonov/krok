use std::fs;

use anyhow::{Context, Result};

use crate::config::{Config, save_config};
use crate::git::Repository;
use crate::logger::Logger;
use crate::wrapper::{
    EXISTING_HOOK_KEY, WrapperStatus, locate_preserved, preserve_foreign_hook, preserved_path,
    set_executable, wrapper_status, write_wrapper,
};

pub fn ensure_installed(
    logger: &dyn Logger,
    repo: &Repository,
    hook_name: &str,
    mut config: Config,
    added_job: bool,
) -> Result<()> {
    fs::create_dir_all(&repo.hooks_dir).context("failed to create hooks directory")?;
    let hook_path = repo.hooks_dir.join(hook_name);
    let status = wrapper_status(&hook_path, hook_name)?;

    if matches!(status, WrapperStatus::DriftedForeign) {
        preserve_and_save(logger, repo, hook_name, &mut config, added_job)?;
    } else if added_job {
        save_config(&repo.git_dir, &config)?;
    }

    if is_fully_installed(&status, repo, hook_name, &config) {
        set_executable(&hook_path)?;
        return Ok(());
    }

    if matches!(status, WrapperStatus::Aligned) {
        set_executable(&hook_path)?;
    } else {
        write_wrapper(&hook_path, hook_name)?;
    }

    logger.debug(&format!(
        "installed krok as hook '{}' at {}",
        hook_name,
        hook_path.display()
    ));
    Ok(())
}

pub fn preserve_and_save(
    logger: &dyn Logger,
    repo: &Repository,
    hook_name: &str,
    config: &mut Config,
    added_job: bool,
) -> Result<()> {
    let hook_path = repo.hooks_dir.join(hook_name);
    let jobs = config.hooks.get_mut(hook_name).expect("entry exists");
    let previous_len = jobs.len();
    preserve_foreign_hook(logger, &repo.git_dir, &hook_path, hook_name, jobs)?;
    if !added_job && jobs.len() == previous_len {
        return Ok(());
    }

    if let Err(err) = save_config(&repo.git_dir, config) {
        // The original is still active. The exclusive copy would block a retry.
        let backup = preserved_path(&repo.git_dir, hook_name);
        if let Err(cleanup) = fs::remove_file(&backup) {
            return Err(err.context(format!("failed to remove {}: {cleanup}", backup.display())));
        }
        return Err(err);
    }
    Ok(())
}

fn is_fully_installed(
    status: &WrapperStatus,
    repo: &Repository,
    hook_name: &str,
    config: &Config,
) -> bool {
    if !matches!(status, WrapperStatus::Aligned) {
        return false;
    }
    let Some(jobs) = config.hooks.get(hook_name) else {
        return false;
    };
    // Wherever it was left, and not only where krok would put it now, or an
    // upgrade would read every hook installed by an earlier one as unfinished.
    !jobs.iter().any(|j| j.key == EXISTING_HOOK_KEY)
        || locate_preserved(&repo.git_dir, &repo.hooks_dir, hook_name).is_some()
}
