use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::config::Job;
use crate::env::GIT_DIR_VAR;
use crate::logger::Logger;

const KROK_MARKER: &str = "git hook manager wrapper";

/// Reserved job key: the hook that was already in place when krok took over.
pub const EXISTING_HOOK_KEY: &str = "existing-hook";

pub enum WrapperStatus {
    Aligned,
    Missing,
    DriftedKrok,
    DriftedForeign,
}

pub fn expected_wrapper(hook_name: &str) -> String {
    format!("#!/usr/bin/env sh\n# {KROK_MARKER}\nexec krok run {hook_name} \"$@\"\n")
}

pub fn wrapper_status(hook_path: &Path, hook_name: &str) -> Result<WrapperStatus> {
    match fs::symlink_metadata(hook_path) {
        Ok(metadata) if metadata.is_symlink() => bail!(
            "refusing to modify hook '{}' because it is a symlink. Resolve the symlink manually before retrying.",
            hook_path.display()
        ),
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(WrapperStatus::Missing);
        }
        Err(err) => {
            return Err(err)
                .with_context(|| format!("failed to inspect hook at {}", hook_path.display()));
        }
    }
    let content = fs::read(hook_path)
        .with_context(|| format!("failed to read hook at {}", hook_path.display()))?;
    if content == expected_wrapper(hook_name).as_bytes() {
        return Ok(WrapperStatus::Aligned);
    }

    let marker = format!("# {KROK_MARKER}");
    let second_line = content
        .split(|&byte| byte == b'\n')
        .nth(1)
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    if content.starts_with(b"#!") && second_line == Some(marker.as_bytes()) {
        Ok(WrapperStatus::DriftedKrok)
    } else {
        Ok(WrapperStatus::DriftedForeign)
    }
}

pub fn stage_wrapper(hook_path: &Path, hook_name: &str) -> Result<PathBuf> {
    let temporary = hook_path.with_file_name(format!(".krok+wrapper.{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temporary)
        .with_context(|| format!("failed to create {}", temporary.display()))?;
    let result = (|| {
        file.write_all(expected_wrapper(hook_name).as_bytes())
            .with_context(|| format!("failed to write {}", temporary.display()))?;
        #[cfg(unix)]
        if let Ok(metadata) = fs::metadata(hook_path) {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(
                metadata.permissions().mode() & 0o777,
            ))?;
        }
        set_executable(&temporary)?;
        Ok(())
    })();
    drop(file);
    if let Err(err) = result {
        let _ = fs::remove_file(&temporary);
        return Err(err);
    }
    Ok(temporary)
}

/// Where a foreign hook is kept once krok has taken over its file.
///
/// Under the git directory rather than the hooks directory, alongside the
/// config naming it, so the two cannot come apart.
pub fn preserved_path(git_dir: &Path, hook_name: &str) -> PathBuf {
    git_dir.join("krok").join(hook_name).join("existing")
}

/// Where an earlier krok kept it: under whichever directory was the hooks
/// directory when it ran - back when krok still followed `core.hooksPath`
/// rather than always using `<git_dir>/hooks`. Read, never written.
fn legacy_preserved_path(hooks_dir: &Path, hook_name: &str) -> PathBuf {
    hooks_dir
        .join(format!("{hook_name}-hooks"))
        .join(format!("existing-{hook_name}"))
}

/// The preserved hook wherever it may be found: where krok writes it now, then
/// wherever an earlier krok's hooks directory was - `hooks_dir` and
/// `<git_dir>/hooks` for the common case they now coincide, and `hooks_dir`
/// alone for a caller still passing the `core.hooksPath`-derived directory an
/// old krok used.
pub fn locate_preserved(git_dir: &Path, hooks_dir: &Path, hook_name: &str) -> Option<PathBuf> {
    [
        preserved_path(git_dir, hook_name),
        legacy_preserved_path(hooks_dir, hook_name),
        legacy_preserved_path(&git_dir.join("hooks"), hook_name),
    ]
    .into_iter()
    .find(|path| path.exists())
}

/// The command that runs the preserved hook.
///
/// It locates itself through the environment krok run exports, so that the
/// runner can hand every job to the shell exactly as written. Spelled as a bare
/// relative path instead, it would need the runner to recognise and rewrite it,
/// and no rule for that can tell it apart from a path of the user's own, such
/// as the './scripts/check.sh' the readme suggests registering.
///
/// Quoted, because the path of the repository may well contain a space.
pub fn preserved_cmd(hook_name: &str) -> String {
    format!("\"${GIT_DIR_VAR}/krok/{hook_name}/existing\" \"$@\"")
}

pub fn preserve_foreign_hook(
    logger: &dyn Logger,
    git_dir: &Path,
    hook_path: &Path,
    hook_name: &str,
    jobs: &mut Vec<Job>,
) -> Result<()> {
    let saved_path = preserved_path(git_dir, hook_name);
    let saved_dir = saved_path
        .parent()
        .expect("the preserved path is built with a parent");
    fs::create_dir_all(saved_dir)
        .with_context(|| format!("failed to create {}", saved_dir.display()))?;

    let mut source = fs::File::open(hook_path)
        .with_context(|| format!("failed to open hook at {}", hook_path.display()))?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(source.metadata()?.permissions().mode() & 0o777);
    }
    let mut saved = match options.open(&saved_path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => bail!(
            "refusing to overwrite preserved hook '{}' with '{}'. Resolve the conflict manually before retrying.",
            saved_path.display(),
            hook_path.display()
        ),
        Err(err) => {
            return Err(err).with_context(|| format!("failed to create {}", saved_path.display()));
        }
    };
    let copied = std::io::copy(&mut source, &mut saved)
        .with_context(|| format!("failed to copy existing hook to {}", saved_path.display()))
        .and_then(|_| set_executable(&saved_path));
    if let Err(err) = copied {
        drop(saved);
        let _ = fs::remove_file(&saved_path);
        return Err(err);
    }

    if !jobs.iter().any(|j| j.key == EXISTING_HOOK_KEY) {
        jobs.insert(
            0,
            Job {
                key: EXISTING_HOOK_KEY.to_string(),
                cmd: preserved_cmd(hook_name),
            },
        );
        logger.debug(&format!(
            "preserved existing hook as {}",
            saved_path.display()
        ));
    }
    Ok(())
}

pub fn set_executable(path: &Path) -> Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .with_context(|| format!("failed to read metadata of {}", path.display()))?
            .permissions();
        if perms.mode() & 0o100 != 0 {
            return Ok(false);
        }
        perms.set_mode(perms.mode() | 0o111);
        fs::set_permissions(path, perms)
            .with_context(|| format!("failed to set executable bit on {}", path.display()))?;
        Ok(true)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn the_wrapper_runs_krok_for_the_hook_it_belongs_to() {
        let wrapper = expected_wrapper("pre-commit");
        assert!(wrapper.starts_with("#!/usr/bin/env sh\n"), "{wrapper}");
        assert!(wrapper.contains(KROK_MARKER), "{wrapper}");
        assert!(
            wrapper.contains("exec krok run pre-commit \"$@\""),
            "{wrapper}"
        );
    }

    #[test]
    fn a_file_that_is_not_there_is_missing_rather_than_foreign() {
        let tmp = TempDir::new().expect("tempdir");
        let status =
            wrapper_status(&tmp.path().join("pre-commit"), "pre-commit").expect("read hook");
        assert!(matches!(status, WrapperStatus::Missing));
    }

    #[test]
    fn a_directory_at_the_hook_path_is_a_read_error() {
        let tmp = TempDir::new().expect("tempdir");
        assert!(wrapper_status(tmp.path(), "pre-commit").is_err());
    }

    #[test]
    fn the_wrapper_as_written_is_aligned() {
        let tmp = TempDir::new().expect("tempdir");
        let path = tmp.path().join("pre-commit");
        fs::write(&path, expected_wrapper("pre-commit")).expect("write");
        assert!(matches!(
            wrapper_status(&path, "pre-commit").expect("read hook"),
            WrapperStatus::Aligned
        ));
    }

    // The marker is what separates a wrapper an older krok wrote, which may be
    // replaced, from a script belonging to someone else, which may not.
    #[test]
    fn the_marker_decides_who_a_changed_file_belongs_to() {
        let tmp = TempDir::new().expect("tempdir");
        let path = tmp.path().join("pre-commit");

        fs::write(
            &path,
            format!("#!/bin/sh\r\n# {KROK_MARKER}\r\nsomething else\r\n"),
        )
        .expect("write");
        assert!(matches!(
            wrapper_status(&path, "pre-commit").expect("read hook"),
            WrapperStatus::DriftedKrok
        ));

        fs::write(&path, "#!/bin/sh\necho mine\n").expect("write");
        assert!(matches!(
            wrapper_status(&path, "pre-commit").expect("read hook"),
            WrapperStatus::DriftedForeign
        ));
    }

    // A wrapper written for one hook is not the wrapper of another, or recover
    // would call an unrelated hook up to date.
    #[test]
    fn a_wrapper_for_another_hook_has_drifted() {
        let tmp = TempDir::new().expect("tempdir");
        let path = tmp.path().join("pre-push");
        fs::write(&path, expected_wrapper("pre-commit")).expect("write");
        assert!(matches!(
            wrapper_status(&path, "pre-push").expect("read hook"),
            WrapperStatus::DriftedKrok
        ));
    }

    #[test]
    fn the_preserved_hook_is_named_after_the_hook_it_replaced() {
        let path = preserved_path(Path::new("/repo/.git"), "pre-commit");
        assert!(path.ends_with("krok/pre-commit/existing"), "{path:?}");
    }

    // Kept under the git directory rather than the hooks directory, alongside
    // the config naming it.
    #[test]
    fn the_preserved_hook_is_kept_under_the_git_directory() {
        let git_dir = Path::new("/repo/.git");
        assert!(
            preserved_path(git_dir, "pre-commit").starts_with(git_dir.join("krok")),
            "the preserved hook left the git directory"
        );
    }

    // The command has to name the file preserved_path returns, through the
    // variable krok run exports rather than as a path of its own.
    #[test]
    fn the_preserved_command_points_at_the_preserved_file() {
        let cmd = preserved_cmd("pre-commit");
        assert_eq!(
            cmd,
            format!("\"${GIT_DIR_VAR}/krok/pre-commit/existing\" \"$@\"")
        );

        let tail = preserved_path(Path::new("git-dir"), "pre-commit");
        let tail = tail
            .strip_prefix("git-dir")
            .expect("built from that prefix");
        assert!(
            cmd.contains(&crate::shell::shell_path(tail)),
            "{cmd} does not name {tail:?}"
        );
    }

    // An upgrade finds the file where it was left, or a hook krok has taken over
    // would look uninstalled and be preserved a second time.
    #[test]
    fn a_preserved_hook_of_an_earlier_krok_is_still_found() {
        let tmp = TempDir::new().expect("tempdir");
        let git_dir = tmp.path().join(".git");
        let hooks_dir = tmp.path().join(".husky");

        assert_eq!(locate_preserved(&git_dir, &hooks_dir, "pre-commit"), None);

        for stale in [
            legacy_preserved_path(&hooks_dir, "pre-commit"),
            legacy_preserved_path(&git_dir.join("hooks"), "pre-commit"),
        ] {
            fs::create_dir_all(stale.parent().expect("a parent")).expect("create");
            fs::write(&stale, "#!/bin/sh\n").expect("write");
            assert_eq!(
                locate_preserved(&git_dir, &hooks_dir, "pre-commit"),
                Some(stale.clone())
            );
            fs::remove_file(&stale).expect("remove");
        }
    }
}
