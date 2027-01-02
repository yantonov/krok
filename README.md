# krok — Git Hook Manager

`krok` lets you attach multiple commands to a Git hook without maintaining shell scripts. It requires a working tree. Bare repositories are unsupported.

## Table of Contents

- [How it works](#how-it-works)
- [Installation](#installation)
  - [Automated installation](#automated-installation)
  - [Download prebuilt binary](#download-prebuilt-binary)
  - [Build from source](#build-from-source)
- [Commands](#commands)
  - [add](#add)
  - [run](#run)
  - [recover](#recover)
  - [config show](#config-show)
  - [config edit](#config-edit)
  - [config path](#config-path)
- [Configuration file](#configuration-file)
- [Run mode](#run-mode)
- [Error handling](#error-handling)
- [Inspired by](#inspired-by)

---

## How it works

The first time you run `krok add <hook-name> <command>`, krok installs a small shell wrapper at `.git/hooks/<hook-name>`. When Git invokes the wrapper, it calls `krok run <hook-name> "$@"` to run the registered jobs in order.

Each `krok add` checks the wrapper before registering the command. It can restore a missing or outdated wrapper, repair execute permissions on Unix, or preserve a replacement script. This check also runs when the command is already registered.

Jobs are stored in `.git/krok-config.yml`, which you can inspect or edit directly. Throughout this guide, `.git` stands for the common Git directory reported by `git rev-parse --git-common-dir`. Linked worktrees share the same config and wrappers. A submodule has its own config and wrappers, even when its `.git` is a file pointing elsewhere.

If `.git/krok-config.yml` is a symlink, `add`, `recover` and `config edit` refuse to proceed, even if the target is missing. Resolve the symlink manually before retrying. With a valid symlink, `config show` and `run` read the target, and `config path` prints the path to the symlink.

Concurrent `add`, `recover` and `config edit` commands wait for each other, including across linked worktrees. They use an OS lock on `.git/krok-config.lock`. The file stays in place after the process exits and the OS releases the lock. Avoid editing the config manually while any of these commands is running.

---

## Installation

On Windows, krok runs under the sh that git ships, so it expects Git Bash.

### Automated installation

Downloads the latest release and installs it to `~/.local/bin` in one step. Requires `curl`.

```sh
curl -fsSL https://raw.githubusercontent.com/yantonov/krok/master/bin/install/install.sh | sh
```

### Download prebuilt binary

If you don't like to use curl + bash approach due to security reasons, for example, you can download prebuilt binary.

1. Go to the [Releases](https://github.com/yantonov/krok/releases) page.
2. Download the archive for your platform.
3. Extract and place the binary somewhere on your `$PATH`:

```sh
tar -xzf <archive>.tar.gz
mkdir -p ~/.local/bin
cp krok ~/.local/bin/krok
chmod +x ~/.local/bin/krok
```

### Build from source

**Prerequisites:** Rust toolchain (`cargo`).

```sh
git clone https://github.com/yantonov/krok.git
cd krok
bin/install/install-from-source.sh
```

This builds a release binary and copies it to `~/.local/bin/krok`.

---

Verify the installation:

```sh
krok --version
```

---

## Commands

### add

```sh
krok add [--force|-f] <hook-name> <command>
```

Pass the entire shell command as one non-empty string. If you previously used `krok add pre-commit cargo test`, change it to `krok add pre-commit 'cargo test'`.

A new command is appended to the named hook’s job list after the [wrapper check](#how-it-works).

- `<hook-name>` is validated against the list of built-in git hook names from [`githooks(5)`](https://git-scm.com/docs/githooks). Pass `--force` (`-f`) to allow a custom hook or a newer Git hook.
- All hook names must be non-empty and contain only ASCII letters, digits, hyphens, underscores and dots. Names cannot start with a hyphen or equal `.` or `..`. These rules apply to `add`, `recover` and `run`, even with `--force`.
- The job key is derived from the command by joining runs of ASCII letters and digits with `-`. The key `existing-hook` is reserved for preserved hooks, so a command such as `./existing-hook` gets `existing-hook-2`.
- Registering the same command again succeeds without adding a duplicate job. A different command that derives the same key gets a numbered key.
- Both `add` and `recover` refuse to modify a hook that is a symlink, even if its target is missing. Resolve the symlink manually before retrying.
- If a non-krok hook script already exists at `.git/hooks/<hook-name>`, it is preserved at `.git/krok/<hook-name>/existing` and registered as the first job so it continues to run. If the backup path is already occupied, both `add` and `recover` stop and identify the two files. Resolve the conflict manually before retrying.
- krok always installs to `.git/hooks/<hook-name>` to avoid writing into tracked directories. **If `core.hooksPath` points elsewhere, Git will skip the krok wrapper** unless a hook there invokes it. `add` and `recover` warn on stderr when the directories differ. Check the setting with `git config --get core.hooksPath`.

**Examples:**

```sh
krok add pre-commit 'cargo test'
krok add pre-commit 'cargo clippy -- -D warnings'
krok add pre-commit './check.sh "hello world"'
krok add commit-msg './scripts/check-message.sh "$1"'
krok add pre-push './scripts/check-push.sh "$@"'
krok add --force custom-experimental-hook ./scripts/custom.sh
```

### run

```sh
krok run <hook-name> [hook-args...]
```

Invoked by the wrapper script that git executes — you normally do not call this yourself. It loads the job list for `<hook-name>` from `.git/krok-config.yml` and runs each command sequentially, making Git’s arguments available as [shell positional parameters](#run-mode).

A known Git hook with no jobs exits successfully. A custom hook must have a config entry, even if its job list is empty. Otherwise `run` reports an unknown hook.

### recover

```sh
krok recover [--force|-f] <hook-name>
```

Restores the wrapper script at `.git/hooks/<hook-name>` when it has drifted from what `krok` expects. `<hook-name>` is validated the same way as in [`add`](#add); use `--force` (`-f`) to allow a custom name. Use this after another tool overwrites the hook, after you upgrade `krok` and want to bring the wrapper in sync, or after the file has been deleted.

The hook must have an entry in the config. If the hook is a symlink or preserving a replacement would overwrite a backup, `recover` stops and asks you to resolve the conflict. Otherwise, the action depends on the wrapper file.

| Current state | Action | Message |
|---|---|---|
| Matches the canonical wrapper but lacks execute permissions (Unix) | restore execute permissions without rewriting the file (also done by `add`) | `restored execute permissions for '<name>'` |
| Matches the canonical wrapper and is executable | nothing | `hook '<name>' is up to date` |
| File missing | write the wrapper | `wrote wrapper for '<name>'` |
| Older / modified krok wrapper | overwrite | `replaced outdated krok wrapper for '<name>'` |
| A foreign (non-krok) script | preserve it to `.git/krok/<hook>/existing` and register as the first job, then write the wrapper | `preserved foreign hook and wrote krok wrapper for '<name>'` |

### config show

```sh
krok config show
```

Prints the contents of `.git/krok-config.yml` to stdout. Must be run from the repository root. Errors out if no config file exists.

### config edit

```sh
krok config edit
```

Opens `.git/krok-config.yml` in the editor reported by `git var GIT_EDITOR` (which respects `$GIT_EDITOR`, `core.editor`, `$VISUAL`, `$EDITOR`, in that order). Must be run from the repository root. Errors out if no config file exists — use `krok add` first.

After the editor exits successfully, krok checks the edited configuration. If parsing fails, krok reports the error and keeps your edits. Run `krok config edit` again to correct them.

The lock covers editing and validation. If your editor opens a separate window and returns immediately, configure it to wait for the file to close (for example, `GIT_EDITOR="code --wait" krok config edit`).

### config path

```sh
krok config path
```

Prints the absolute path to `.git/krok-config.yml`. Must be run from the repository root. Errors out if no config file exists — use `krok add` first.

---

## Configuration file

Jobs are stored in `.git/krok-config.yml`:

```yaml
hooks:
  pre-commit:
  - key: cargo-test
    cmd: cargo test
  - key: cargo-clippy-D-warnings
    cmd: cargo clippy -- -D warnings
```

| Field | Description                     |
|-------|---------------------------------|
| `key` | Unique identifier within the hook |
| `cmd` | Shell command passed to `sh -c` |

Only `hooks` is allowed at the top level. Each job accepts only `key` and `cmd`. Earlier versions silently ignored extra fields. Remove them with `krok config edit` before running jobs or updating hooks. You can still inspect an invalid file with `krok config show`.

You can edit this file directly to reorder jobs, change commands, or remove entries. When `add` or `recover` rewrites the config, it drops YAML comments and may change formatting and the order of hook names. The order of jobs within each hook is preserved.

Three variables are exported to every job:

| Variable         | Value                                          |
|------------------|------------------------------------------------|
| `KROK_REPO_ROOT` | Top level of the working tree                  |
| `KROK_HOOKS_DIR` | Where hook scripts live: `<git_dir>/hooks`     |
| `KROK_GIT_DIR`   | The git directory shared by every worktree     |

---

## Run mode

When git fires a hook, the wrapper at `.git/hooks/<hook-name>` invokes `krok run <hook-name> "$@"`, forwarding any arguments git passed. `krok` then reads `.git/krok-config.yml` and executes each job in order via:

```sh
sh -c '<cmd>' <hook-name> <arguments git passed>
```

The shell receives the hook name as `$0` and Git’s arguments as `$1`, `$2`, and so on. Use `"$1"` to pass the first argument to a command or `"$@"` to pass them all. Preserved hooks receive all arguments automatically.

**Upgrading:** Earlier versions appended `"$@"` to every job. If a user-defined job relied on that behavior, use `krok config edit` to add `"$@"` to its command. For example, change `./check.sh` to `./check.sh "$@"` to keep forwarding all arguments.

For `pre-push`, `pre-receive`, `post-receive`, `reference-transaction` and `post-rewrite` with multiple jobs, krok buffers Git’s standard input in memory and sends the full input to each job. Single jobs, terminal input and other hooks (including `proc-receive`) use inherited standard input.

Each job starts at the root of the current working tree, even when you invoke `krok run` from a subdirectory. Jobs inherit standard output and standard error from krok.

---

## Error handling

Set `KROK_DEBUG=1` or `KROK_DEBUG=true` to print diagnostic messages to stderr. For example, `KROK_DEBUG=1 krok config show` prints the config path on stderr and the YAML on stdout.

Jobs run **sequentially**. If any job exits with a non-zero code, `krok` stops immediately and prints:

```
[krok] hook 'pre-commit' failed at job 'cargo-test' (cmd: cargo test)
```

The wrapper returns the failed job’s exit code. Git decides what happens next. A failing `pre-commit` stops the commit, while `post-commit` runs after the commit is complete and cannot undo it. See [githooks(5)](https://git-scm.com/docs/githooks) for each hook’s behavior.

---

## Inspired by

`krok` is inspired by — and best understood in contrast with — these existing git hook managers:

1. [hk](https://github.com/jdx/hk) [rust] written in rust (+ package manager is worth checking)
2. [On git hook managers](https://salotz.info/posts/on-git-hook-managers/) — overview post on the design space
3. [pre-commit](https://pre-commit.com/) — [python] feature-rich
4. [autohook](https://github.com/Autohook/Autohook) — nice idea, not intuitive
5. [lefthook](https://github.com/evilmartians/lefthook) — [go] extensive config options

> **Note:** The goal of `krok` is to be the simplest possible git hook manager with a minimalistic config. Where the tools above offer rich configuration, plugin ecosystems, or DSLs, `krok` deliberately stops at *"run these commands in order when this hook fires"* — nothing more.
