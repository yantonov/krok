use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;
use std::process;

use anyhow::{Context, Result, bail};

use crate::config::{Job, load_config};
use crate::env::{GIT_DIR_VAR, HOOKS_DIR_VAR, REPO_ROOT_VAR};
use crate::git;
use crate::hooks;
use crate::logger::Logger;
use crate::shell::{shell_command, shell_path};
use crate::wrapper::EXISTING_HOOK_KEY;

pub fn run(logger: &dyn Logger, hook_name: &str, hook_args: &[String]) -> Result<()> {
    hooks::ensure_valid_syntax(hook_name)?;
    let cwd = std::env::current_dir().context("failed to get current directory")?;
    let repo = git::discover(&cwd)?;

    let config = load_config(&repo.git_dir)?;
    let jobs = match config.hooks.get(hook_name) {
        Some(j) if !j.is_empty() => j,
        None if !hooks::is_known(hook_name) => bail!(
            "unknown hook '{hook_name}'. Check the spelling or register a custom hook with 'krok add --force {hook_name} <command>'"
        ),
        Some(_) | None => return Ok(()),
    };

    // Not $SHELL: a hook has to behave the same for everyone working in the
    // repository, and fish or nu would not read the posix syntax jobs are
    // written in.
    let shell = "sh";

    // Only these hooks receive a complete batch. Waiting for EOF on a
    // bidirectional protocol such as proc-receive would deadlock Git.
    let input = if jobs.len() > 1
        && matches!(
            hook_name,
            "pre-push" | "pre-receive" | "post-receive" | "reference-transaction" | "post-rewrite"
        )
        && !io::stdin().is_terminal()
    {
        let mut bytes = Vec::new();
        io::stdin()
            .lock()
            .read_to_end(&mut bytes)
            .context("failed to read hook input")?;
        Some(bytes)
    } else {
        None
    };

    for job in jobs {
        logger.debug(&format!("[krok] running '{}': {}", job.key, job.cmd));

        let legacy = legacy_preserved_cmd(job, &repo.hooks_dir);
        let script = legacy
            .as_deref()
            .unwrap_or(&job.cmd)
            .trim_end_matches("\r\n");
        let mut command = shell_command(shell, script, hook_name, hook_args);
        command
            // Where git itself fires hooks from.
            .current_dir(&repo.root)
            .env(REPO_ROOT_VAR, shell_path(&repo.root))
            .env(HOOKS_DIR_VAR, shell_path(&repo.hooks_dir))
            .env(GIT_DIR_VAR, shell_path(&repo.git_dir));
        if input.is_some() {
            command.stdin(process::Stdio::piped());
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("failed to start shell for job '{}'", job.key))?;

        let written = match (&input, child.stdin.take()) {
            (Some(bytes), Some(mut pipe)) => pipe.write_all(bytes),
            _ => Ok(()),
        };
        let status = child
            .wait()
            .with_context(|| format!("failed to wait for job '{}'", job.key))?;
        if !status.success() {
            let code = status.code().unwrap_or(1);
            logger.error(&format!(
                "[krok] hook '{}' failed at job '{}' (cmd: {})",
                hook_name, job.key, job.cmd
            ));
            process::exit(code);
        }
        // Jobs are free to ignore the input or read only part of it.
        if let Err(err) = written {
            if err.kind() != io::ErrorKind::BrokenPipe {
                return Err(err)
                    .with_context(|| format!("failed to send input to job '{}'", job.key));
            }
        }
    }

    Ok(())
}

// Older preserved jobs stored just the executable path, either relative to
// the hooks directory or rooted at one of the exported directory variables.
fn legacy_preserved_cmd(job: &Job, hooks_dir: &Path) -> Option<String> {
    if job.key != EXISTING_HOOK_KEY || job.cmd.ends_with(r#" "$@""#) {
        return None;
    }
    if job.cmd.contains('$') {
        return Some(format!("{} \"$@\"", job.cmd));
    }
    Some(format!("\"{}/{}\" \"$@\"", shell_path(hooks_dir), job.cmd))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(key: &str, cmd: &str) -> Job {
        Job {
            key: key.to_string(),
            cmd: cmd.to_string(),
        }
    }

    // What an older krok wrote: a path relative to the hooks directory.
    #[test]
    fn the_reserved_key_of_an_older_config_is_read_against_the_hooks_directory() {
        let cmd = legacy_preserved_cmd(
            &job(EXISTING_HOOK_KEY, "pre-commit-hooks/existing-pre-commit"),
            Path::new("/repo/.git/hooks"),
        );
        assert_eq!(
            cmd.as_deref(),
            Some("\"/repo/.git/hooks/pre-commit-hooks/existing-pre-commit\" \"$@\"")
        );
    }

    #[test]
    fn the_reserved_key_of_a_current_config_is_left_alone() {
        let cmd = crate::wrapper::preserved_cmd("pre-commit");
        assert_eq!(
            legacy_preserved_cmd(&job(EXISTING_HOOK_KEY, &cmd), Path::new("/hooks")),
            None
        );
    }

    #[test]
    fn older_preserved_paths_still_forward_arguments() {
        for cmd in [
            format!("\"${HOOKS_DIR_VAR}/pre-commit-hooks/existing-pre-commit\""),
            format!("\"${GIT_DIR_VAR}/krok/pre-commit/existing\""),
        ] {
            assert_eq!(
                legacy_preserved_cmd(&job(EXISTING_HOOK_KEY, &cmd), Path::new("/hooks")),
                Some(format!("{cmd} \"$@\""))
            );
        }
    }

    // The whole point of the fix this replaced: a job of the user's own is never
    // rewritten, whatever it looks like.
    #[test]
    fn a_job_of_the_users_own_is_never_rewritten() {
        for cmd in [
            "./scripts/check.sh",
            "pre-commit-hooks/existing-pre-commit",
            "cargo test",
        ] {
            assert_eq!(
                legacy_preserved_cmd(&job("scripts-check-sh", cmd), Path::new("/hooks")),
                None,
                "{cmd} was rewritten"
            );
        }
    }
}
