use std::fs;

use anyhow::{Context, Result};

use crate::config::{Config, config_path, save_config, save_config_bytes};
use crate::git::Repository;
use crate::logger::Logger;
use crate::wrapper::{
    EXISTING_HOOK_KEY, WrapperStatus, locate_preserved, preserve_foreign_hook, preserved_path,
    set_executable, stage_wrapper, wrapper_status,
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

    if !matches!(status, WrapperStatus::Aligned) {
        replace_wrapper(logger, repo, hook_name, &mut config, added_job, &status)?;
    } else {
        set_executable(&hook_path)?;
        if added_job {
            save_config(&repo.git_dir, &config)?;
        }
        if is_fully_installed(repo, hook_name, &config) {
            return Ok(());
        }
    }

    logger.debug(&format!(
        "installed krok as hook '{}' at {}",
        hook_name,
        hook_path.display()
    ));
    Ok(())
}

pub fn replace_wrapper(
    logger: &dyn Logger,
    repo: &Repository,
    hook_name: &str,
    config: &mut Config,
    added_job: bool,
    status: &WrapperStatus,
) -> Result<()> {
    let hook_path = repo.hooks_dir.join(hook_name);
    let path = config_path(&repo.git_dir);
    // Keep the original bytes, including comments, until the wrapper is in place.
    let original = match fs::read(&path) {
        Ok(content) => Some(content),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(err).with_context(|| format!("failed to read {}", path.display())),
    };
    let temporary = stage_wrapper(&hook_path, hook_name)?;
    let mut backup = None;
    let result = (|| {
        let mut changed = added_job;
        if matches!(status, WrapperStatus::DriftedForeign) {
            let jobs = config.hooks.get_mut(hook_name).expect("entry exists");
            let previous_len = jobs.len();
            preserve_foreign_hook(logger, &repo.git_dir, &hook_path, hook_name, jobs)?;
            backup = Some(preserved_path(&repo.git_dir, hook_name));
            changed |= jobs.len() != previous_len;
        }
        if changed {
            save_config(&repo.git_dir, config)?;
        }
        if let Err(err) = fs::rename(&temporary, &hook_path) {
            if changed {
                let restored = match original {
                    Some(bytes) => save_config_bytes(&repo.git_dir, &bytes),
                    None => fs::remove_file(&path).context("failed to remove new config"),
                };
                restored.with_context(|| {
                    format!(
                        "failed to install {} ({err}) and restore config",
                        hook_path.display()
                    )
                })?;
            }
            return Err(err).with_context(|| format!("failed to install {}", hook_path.display()));
        }
        Ok(())
    })();
    if let Err(err) = result {
        let _ = fs::remove_file(&temporary);
        if let Some(backup) = backup {
            if let Err(cleanup) = fs::remove_file(&backup) {
                return Err(
                    err.context(format!("failed to remove {}: {cleanup}", backup.display()))
                );
            }
        }
        return Err(err);
    }
    Ok(())
}

fn is_fully_installed(repo: &Repository, hook_name: &str, config: &Config) -> bool {
    let Some(jobs) = config.hooks.get(hook_name) else {
        return false;
    };
    // Wherever it was left, and not only where krok would put it now, or an
    // upgrade would read every hook installed by an earlier one as unfinished.
    !jobs.iter().any(|j| j.key == EXISTING_HOOK_KEY)
        || locate_preserved(&repo.git_dir, &repo.hooks_dir, hook_name).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logger::StdLogger;
    use tempfile::TempDir;

    #[test]
    fn failed_wrapper_rename_restores_the_original_config() {
        let tmp = TempDir::new().unwrap();
        let repo = Repository {
            root: tmp.path().into(),
            git_dir: tmp.path().join(".git"),
            hooks_dir: tmp.path().join(".git/hooks"),
            at_root: true,
        };
        let path = config_path(&repo.git_dir);
        // A directory appearing after the status check prevents the final rename.
        fs::create_dir_all(repo.hooks_dir.join("pre-commit")).unwrap();
        for original in [None, Some("# keep this comment\nhooks: {}\n")] {
            if let Some(content) = original {
                fs::write(&path, content).unwrap();
            }
            let mut config = Config::default();
            config.hooks.insert("pre-commit".into(), vec![]);
            let error = replace_wrapper(
                &StdLogger::new(false),
                &repo,
                "pre-commit",
                &mut config,
                true,
                &WrapperStatus::Missing,
            )
            .unwrap_err();
            assert!(error.to_string().contains("failed to install"), "{error}");
            assert_eq!(fs::read_to_string(&path).ok().as_deref(), original);
            assert_eq!(fs::read_dir(&repo.hooks_dir).unwrap().count(), 1);
        }
    }
}
