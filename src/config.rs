use std::collections::{HashMap, HashSet};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub hooks: HashMap<String, Vec<Job>>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub key: String,
    pub cmd: String,
}

impl Config {
    fn validate(&self) -> Result<()> {
        for (hook, jobs) in &self.hooks {
            crate::hooks::ensure_valid_syntax(hook)?;
            let mut keys = HashSet::new();
            for job in jobs {
                if job.cmd.trim().is_empty() {
                    bail!("empty command for job '{}' in hook '{hook}'", job.key);
                }
                if !keys.insert(&job.key) {
                    bail!("duplicate job key '{}' in hook '{hook}'", job.key);
                }
            }
        }
        Ok(())
    }
}

pub fn config_path(git_dir: &Path) -> std::path::PathBuf {
    git_dir.join("krok-config.yml")
}

// The config is replaced by rename. Keep the lock file in place so every
// writer, including one already waiting, locks the same file.
pub fn open_config_lock(git_dir: &Path) -> Result<fd_lock::RwLock<std::fs::File>> {
    let path = git_dir.join("krok-config.lock");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    Ok(fd_lock::RwLock::new(file))
}

pub fn reject_config_symlink(git_dir: &Path) -> Result<()> {
    let path = config_path(git_dir);
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_symlink() => bail!(
            "refusing to modify config '{}' because it is a symlink. Resolve the symlink manually before retrying.",
            path.display()
        ),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("failed to inspect {}", path.display())),
    }
}

pub fn load_config(git_dir: &Path) -> Result<Config> {
    Ok(ConfigFile::load(git_dir)?.config)
}

pub struct ConfigFile {
    pub config: Config,
    // Preserve comments and formatting if installing the wrapper fails.
    original: Option<String>,
}

impl ConfigFile {
    pub fn load(git_dir: &Path) -> Result<Self> {
        let path = config_path(git_dir);
        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    config: Config::default(),
                    original: None,
                });
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("failed to read config at {}", path.display()));
            }
        };
        let config: Config = yaml_serde::from_str(&content)
            .with_context(|| format!("failed to parse config at {}", path.display()))?;
        config
            .validate()
            .with_context(|| format!("invalid config at {}", path.display()))?;
        Ok(Self {
            config,
            original: Some(content),
        })
    }

    pub fn restore(&self, git_dir: &Path) -> Result<()> {
        match &self.original {
            Some(content) => save_config_bytes(git_dir, content.as_bytes()),
            None => {
                std::fs::remove_file(config_path(git_dir)).context("failed to remove new config")
            }
        }
    }
}

pub fn save_config(git_dir: &Path, config: &Config) -> Result<()> {
    let content = yaml_serde::to_string(config).context("failed to serialize config")?;
    save_config_bytes(git_dir, content.as_bytes())
}

fn save_config_bytes(git_dir: &Path, content: &[u8]) -> Result<()> {
    let path = config_path(git_dir);

    let temporary = path.with_file_name(format!(
        "{}.{}.tmp",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    let mode = match std::fs::metadata(&path) {
        Ok(metadata) => {
            // Keep the temporary file private until its contents are complete.
            options.mode(0o600);
            Some(metadata.permissions().mode() & 0o777)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return Err(err).with_context(|| format!("failed to inspect {}", path.display()));
        }
    };

    let mut file = options.open(&temporary).with_context(|| {
        format!(
            "failed to create temporary config at {}",
            temporary.display()
        )
    })?;
    let result = (|| {
        file.write_all(content)
            .with_context(|| format!("failed to write config at {}", temporary.display()))?;
        #[cfg(unix)]
        if let Some(mode) = mode {
            file.set_permissions(std::fs::Permissions::from_mode(mode))
                .with_context(|| {
                    format!("failed to preserve permissions for {}", path.display())
                })?;
        }
        drop(file);
        std::fs::rename(&temporary, &path)
            .with_context(|| format!("failed to replace config at {}", path.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn one_job(cmd: &str) -> Config {
        let mut config = Config::default();
        config.hooks.insert(
            "pre-commit".to_string(),
            vec![Job {
                key: "job".to_string(),
                cmd: cmd.to_string(),
            }],
        );
        config
    }

    #[test]
    fn a_saved_config_loads_back() {
        let tmp = TempDir::new().expect("tempdir");
        let config = one_job("cargo test");
        save_config(tmp.path(), &config).expect("save");
        assert_eq!(load_config(tmp.path()).expect("load"), config);
    }

    // Landing on a file that already exists is the part that differs by platform.
    #[test]
    fn saving_replaces_a_config_already_there() {
        let tmp = TempDir::new().expect("tempdir");
        save_config(tmp.path(), &one_job("first")).expect("save");
        save_config(tmp.path(), &one_job("second")).expect("save again");
        assert_eq!(load_config(tmp.path()).expect("load"), one_job("second"));
    }

    #[test]
    fn saving_refuses_an_existing_temporary_file() {
        let tmp = TempDir::new().unwrap();
        let path = tmp
            .path()
            .join(format!("krok-config.yml.{}.tmp", std::process::id()));
        std::fs::write(&path, "unrelated").unwrap();
        assert!(save_config(tmp.path(), &one_job("true")).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "unrelated");
        assert!(!config_path(tmp.path()).exists());
    }

    #[cfg(unix)]
    #[test]
    fn saving_refuses_a_temporary_symlink() {
        let tmp = TempDir::new().unwrap();
        let path = tmp
            .path()
            .join(format!("krok-config.yml.{}.tmp", std::process::id()));
        let target = tmp.path().join("unrelated");
        std::fs::write(&target, "original").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(save_config(tmp.path(), &one_job("true")).is_err());
        assert_eq!(std::fs::read_link(path).unwrap(), target);
        assert_eq!(std::fs::read_to_string(target).unwrap(), "original");
    }

    #[test]
    fn failed_config_rename_removes_the_temporary_file() {
        let tmp = TempDir::new().unwrap();
        let path = config_path(tmp.path());
        std::fs::create_dir(&path).unwrap();
        assert!(save_config(tmp.path(), &one_job("true")).is_err());
        assert!(path.is_dir());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn no_working_file_is_left_beside_the_config() {
        let tmp = TempDir::new().expect("tempdir");
        save_config(tmp.path(), &one_job("cargo test")).expect("save");

        let left: Vec<String> = std::fs::read_dir(tmp.path())
            .expect("read dir")
            .map(|entry| entry.expect("entry").file_name().to_string_lossy().into())
            .collect();
        assert_eq!(left, vec!["krok-config.yml".to_string()], "{left:?}");
    }

    #[test]
    fn a_directory_with_no_config_loads_as_empty() {
        let tmp = TempDir::new().expect("tempdir");
        assert_eq!(load_config(tmp.path()).expect("load"), Config::default());
    }
}
