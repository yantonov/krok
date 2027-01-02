use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::config::{ConfigFile, save_config};
use crate::git::Repository;
use crate::logger::Logger;
use crate::wrapper::{
    WrapperStatus, preserve_foreign_hook, preserved_path, set_executable, stage_wrapper,
    wrapper_status,
};

pub enum Outcome {
    Unchanged,
    RestoredPermissions,
    Installed,
    Replaced,
    Preserved,
}

pub fn ensure_installed(
    logger: &dyn Logger,
    repo: &Repository,
    hook_name: &str,
    mut file: ConfigFile,
    mut changed: bool,
) -> Result<Outcome> {
    fs::create_dir_all(&repo.hooks_dir).context("failed to create hooks directory")?;
    let hook = repo.hooks_dir.join(hook_name);
    let status = wrapper_status(&hook, hook_name)?;
    if repo.git_hooks_dir != repo.hooks_dir
        && repo.git_hooks_dir.canonicalize().ok() != repo.hooks_dir.canonicalize().ok()
    {
        logger.error(&format!(
            "warning: core.hooksPath points to '{}'. Git will skip '{}' unless the active hook invokes it.",
            repo.git_hooks_dir.display(), hook.display()
        ));
    }
    let outcome = match status {
        WrapperStatus::Aligned => {
            let restored = set_executable(&hook)?;
            if changed {
                save_config(&repo.git_dir, &file.config)?;
            }
            return Ok(if restored {
                Outcome::RestoredPermissions
            } else {
                Outcome::Unchanged
            });
        }
        WrapperStatus::Missing => Outcome::Installed,
        WrapperStatus::DriftedKrok => Outcome::Replaced,
        WrapperStatus::DriftedForeign => Outcome::Preserved,
    };

    let temporary = stage_wrapper(&hook, hook_name)?;
    let foreign = matches!(outcome, Outcome::Preserved);
    if foreign {
        let jobs = file.config.hooks.get_mut(hook_name).expect("entry exists");
        match preserve_foreign_hook(logger, &repo.git_dir, &hook, hook_name, jobs) {
            Ok(registered) => changed |= registered,
            Err(err) => {
                let _ = fs::remove_file(&temporary);
                return Err(err);
            }
        }
    }

    if let Err(err) = publish_wrapper(&repo.git_dir, &temporary, &hook, changed.then_some(&file)) {
        if foreign {
            let backup = preserved_path(&repo.git_dir, hook_name);
            if let Err(cleanup) = fs::remove_file(&backup) {
                return Err(
                    err.context(format!("failed to remove {}: {cleanup}", backup.display()))
                );
            }
        }
        return Err(err);
    }

    Ok(outcome)
}

fn publish_wrapper(
    git_dir: &Path,
    temporary: &Path,
    hook: &Path,
    changed: Option<&ConfigFile>,
) -> Result<()> {
    if let Some(file) = changed {
        if let Err(err) = save_config(git_dir, &file.config) {
            let _ = fs::remove_file(temporary);
            return Err(err);
        }
    }
    if let Err(err) = fs::rename(temporary, hook) {
        let _ = fs::remove_file(temporary);
        if let Some(file) = changed {
            file.restore(git_dir).with_context(|| {
                format!(
                    "failed to install {} ({err}) and restore config",
                    hook.display()
                )
            })?;
        }
        return Err(err).with_context(|| format!("failed to install {}", hook.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::config_path;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    #[test]
    fn failed_wrapper_rename_restores_the_original_config() {
        let tmp = TempDir::new().unwrap();
        let git_dir = tmp.path();
        let path = config_path(git_dir);
        let hooks = git_dir.join("hooks");
        let hook = hooks.join("pre-commit");
        // A directory appearing after the status check prevents the final rename.
        fs::create_dir_all(&hook).unwrap();
        for original in [None, Some("# keep this comment\nhooks: {}\n")] {
            if let Some(content) = original {
                fs::write(&path, content).unwrap();
                #[cfg(unix)]
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            }
            let mut file = ConfigFile::load(git_dir).unwrap();
            file.config.hooks.insert("pre-commit".into(), vec![]);
            let temporary = stage_wrapper(&hook, "pre-commit").unwrap();
            let error = publish_wrapper(git_dir, &temporary, &hook, Some(&file)).unwrap_err();
            assert!(error.to_string().contains("failed to install"), "{error}");
            assert_eq!(fs::read_to_string(&path).ok().as_deref(), original);
            #[cfg(unix)]
            if original.is_some() {
                assert_eq!(
                    fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
            assert_eq!(fs::read_dir(&hooks).unwrap().count(), 1);
        }
    }
}
