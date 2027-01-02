use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

fn krok_bin() -> &'static str {
    env!("CARGO_BIN_EXE_krok")
}

fn run_krok(cwd: &Path, args: &[&str]) {
    let output = Command::new(krok_bin())
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("failed to execute krok");
    assert!(
        output.status.success(),
        "krok {:?} failed: stdout={} stderr={}",
        args,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git(cwd: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("failed to execute git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_init_with_a_commit(cwd: &Path) {
    git_init(cwd);
    git(
        cwd,
        &[
            "-c",
            "user.email=krok@example.invalid",
            "-c",
            "user.name=krok",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
}

fn git_init(cwd: &Path) {
    let status = Command::new("git")
        .arg("init")
        .current_dir(cwd)
        .status()
        .expect("failed to execute git init");
    assert!(status.success(), "git init failed");
}

#[test]
fn installing_two_hooks_merges_config() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();

    git_init(repo);

    run_krok(repo, &["add", "pre-commit", "echo one"]);
    run_krok(repo, &["add", "pre-push", "echo two"]);

    let config_path = repo.join(".git").join("krok-config.yml");
    let content = std::fs::read_to_string(&config_path).expect("read config");

    let value: yaml_serde::Value = yaml_serde::from_str(&content).expect("parse yaml");
    let hooks = value
        .get("hooks")
        .and_then(|h| h.as_mapping())
        .expect("config must contain a `hooks` mapping");

    assert!(
        hooks.contains_key(yaml_serde::Value::String("pre-commit".into())),
        "config missing pre-commit after second install: {content}"
    );
    assert!(
        hooks.contains_key(yaml_serde::Value::String("pre-push".into())),
        "config missing pre-push after second install: {content}"
    );

    assert!(
        repo.join(".git").join("hooks").join("pre-commit").exists(),
        "pre-commit wrapper missing"
    );
    assert!(
        repo.join(".git").join("hooks").join("pre-push").exists(),
        "pre-push wrapper missing"
    );
}

#[test]
fn add_on_uninstalled_hook_installs_wrapper_then_adds_job() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();

    git_init(repo);

    // No prior `install` call.
    run_krok(repo, &["add", "pre-commit", "echo hello"]);

    let wrapper = repo.join(".git").join("hooks").join("pre-commit");
    assert!(
        wrapper.exists(),
        "pre-commit wrapper missing — add should have installed it"
    );

    let content =
        std::fs::read_to_string(repo.join(".git").join("krok-config.yml")).expect("read config");
    let value: yaml_serde::Value = yaml_serde::from_str(&content).expect("parse yaml");
    let jobs = value
        .get("hooks")
        .and_then(|h| h.get("pre-commit"))
        .and_then(|j| j.as_sequence())
        .expect("config must have hooks.pre-commit as a sequence");

    let has_echo_job = jobs
        .iter()
        .any(|job| job.get("cmd").and_then(|c| c.as_str()) == Some("echo hello"));
    assert!(
        has_echo_job,
        "expected 'echo hello' job in config: {content}"
    );
}

fn fwd_slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn write_script(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create script directory");
    }
    std::fs::write(path, format!("#!/usr/bin/env sh\n{body}\n")).expect("write script");

    // Git bash takes the leading '#!' as the executable bit, so this only has
    // to be done where the bit is real.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)
            .expect("script metadata")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).expect("set script permissions");
    }
}

#[test]
fn run_executes_jobs_in_registered_order() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let log = repo.join("order.log");
    let log_str = fwd_slash(&log);

    run_krok(
        repo,
        &["add", "pre-commit", &format!("echo first >> {log_str}")],
    );
    run_krok(
        repo,
        &["add", "pre-commit", &format!("echo second >> {log_str}")],
    );
    run_krok(
        repo,
        &["add", "pre-commit", &format!("echo third >> {log_str}")],
    );

    run_krok(repo, &["run", "pre-commit"]);

    let content = std::fs::read_to_string(&log).expect("read log file");
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(
        lines,
        vec!["first", "second", "third"],
        "jobs ran out of order: {content}"
    );
}

#[test]
fn run_fails_when_any_job_fails() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let marker = repo.join("after.txt");
    let marker_str = fwd_slash(&marker);

    run_krok(repo, &["add", "pre-commit", "true"]);
    run_krok(repo, &["add", "pre-commit", "false"]);
    run_krok(
        repo,
        &["add", "pre-commit", &format!("echo done > {marker_str}")],
    );

    let output = Command::new(krok_bin())
        .args(["run", "pre-commit"])
        .current_dir(repo)
        .output()
        .expect("failed to execute krok run");

    assert!(
        !output.status.success(),
        "krok run should fail when a job fails; stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !marker.exists(),
        "third job ran despite earlier failure — marker file should not exist"
    );
}

#[test]
fn yaml_command_with_trailing_newline_stops_the_hook_on_failure() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    std::fs::write(
        repo.join(".git/krok-config.yml"),
        "hooks:
  pre-commit:
  - key: check
    cmd: |
      sh -c 'exit 17'
  - key: after
    cmd: echo ran > after.txt
",
    )
    .expect("write config");

    let output = Command::new(krok_bin())
        .args(["run", "pre-commit"])
        .current_dir(repo)
        .output()
        .expect("run hook");
    assert_eq!(output.status.code(), Some(17));
    assert!(!repo.join("after.txt").exists());
}

#[test]
fn trailing_newlines_keep_hook_arguments_on_the_command() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    run_krok(
        repo,
        &[
            "add",
            "commit-msg",
            "printf '[%s]' \"$1\" > captured\r\n\r\n",
        ],
    );
    run_krok(repo, &["run", "commit-msg", "message file"]);
    let captured = std::fs::read_to_string(repo.join("captured")).expect("read argument");
    assert_eq!(captured, "[message file]");
}

#[test]
fn add_appends_multiple_jobs_to_same_hook() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    run_krok(repo, &["add", "pre-commit", "echo one"]);
    run_krok(repo, &["add", "pre-commit", "echo two"]);
    run_krok(repo, &["add", "pre-commit", "echo three"]);

    let content =
        std::fs::read_to_string(repo.join(".git").join("krok-config.yml")).expect("read config");
    let value: yaml_serde::Value = yaml_serde::from_str(&content).expect("parse yaml");
    let jobs = value
        .get("hooks")
        .and_then(|h| h.get("pre-commit"))
        .and_then(|j| j.as_sequence())
        .expect("hooks.pre-commit must be a sequence");

    assert_eq!(
        jobs.len(),
        3,
        "expected 3 jobs after three adds, got: {content}"
    );
}

#[test]
fn user_scripts_skip_the_reserved_existing_hook_key() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    for script in ["existing-hook", "existing_hook"] {
        write_script(&repo.join(script), &format!("echo ran > {script}.ran"));
        run_krok(repo, &["add", "pre-commit", &format!("./{script}")]);
    }

    run_krok(repo, &["run", "pre-commit"]);
    assert!(repo.join("existing-hook.ran").exists());
    assert!(repo.join("existing_hook.ran").exists());

    let config = std::fs::read_to_string(repo.join(".git/krok-config.yml")).expect("read config");
    let value: yaml_serde::Value = yaml_serde::from_str(&config).expect("parse yaml");
    let jobs = &value["hooks"]["pre-commit"];
    assert_eq!(jobs[0]["key"].as_str(), Some("existing-hook-2"));
    assert_eq!(jobs[1]["key"].as_str(), Some("existing-hook-3"));
}

#[test]
fn two_commands_that_derive_one_key_both_register() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    run_krok(repo, &["add", "pre-commit", "cargo clippy -- -D warnings"]);
    run_krok(repo, &["add", "pre-commit", "cargo clippy -D warnings"]);

    let config =
        std::fs::read_to_string(repo.join(".git").join("krok-config.yml")).expect("read config");
    let value: yaml_serde::Value = yaml_serde::from_str(&config).expect("parse yaml");
    let jobs = value
        .get("hooks")
        .and_then(|h| h.get("pre-commit"))
        .and_then(|j| j.as_sequence())
        .expect("hooks.pre-commit must be a sequence");

    assert_eq!(
        jobs.len(),
        2,
        "both commands should be registered: {config}"
    );
    let keys: Vec<&str> = jobs
        .iter()
        .filter_map(|job| job.get("key").and_then(|k| k.as_str()))
        .collect();
    assert_ne!(keys[0], keys[1], "the two jobs share a key: {config}");
}

// The script that bootstraps a checkout registers the same job every time it
// runs, under `set -e`. Asking for one already registered has to be an answer,
// not a failure.
#[test]
fn add_of_a_job_already_registered_changes_nothing() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    run_krok(repo, &["add", "pre-commit", "echo same"]);
    let after_first =
        std::fs::read_to_string(repo.join(".git").join("krok-config.yml")).expect("read config");

    let output = Command::new(krok_bin())
        .args(["add", "pre-commit", "echo same"])
        .current_dir(repo)
        .output()
        .expect("failed to execute krok");

    assert!(
        output.status.success(),
        "registering a job twice failed; stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("already registered"),
        "expected to be told the job was already there, got stdout: {stdout}"
    );

    let after_second =
        std::fs::read_to_string(repo.join(".git").join("krok-config.yml")).expect("read config");
    assert_eq!(
        after_second, after_first,
        "the second add wrote to the config"
    );
}

// Re-running that script is also how a wrapper someone deleted comes back, so
// answering that the job is already registered may not come first.
#[test]
fn add_of_a_job_already_registered_still_writes_the_wrapper_back() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    run_krok(repo, &["add", "pre-commit", "echo same"]);
    let wrapper = repo.join(".git").join("hooks").join("pre-commit");
    std::fs::remove_file(&wrapper).expect("remove the wrapper");

    run_krok(repo, &["add", "pre-commit", "echo same"]);

    assert!(wrapper.exists(), "the wrapper was not written back");
}

#[test]
fn add_rejects_split_commands_before_installing() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let output = Command::new(krok_bin())
        .args(["add", "pre-commit", "./check.sh", "hello world"])
        .current_dir(repo)
        .output()
        .expect("run krok add");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("quote") && stderr.contains("krok add pre-commit 'cargo test'"),
        "{stderr}"
    );
    assert!(!repo.join(".git/hooks/pre-commit").exists());
    assert!(!repo.join(".git/krok-config.yml").exists());
}

#[test]
fn add_preserves_quoting_inside_a_single_command() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    let command = r#"printf '[%s]' "hello world" "" > result"#;
    run_krok(repo, &["add", "pre-commit", command]);
    run_krok(repo, &["run", "pre-commit"]);

    let result = std::fs::read_to_string(repo.join("result")).expect("read result");
    assert_eq!(result, "[hello world][]");
}

#[test]
fn add_rejects_a_blank_command() {
    let tmp = TempDir::new().expect("tempdir");
    git_init(tmp.path());
    let output = Command::new(krok_bin())
        .args(["add", "pre-commit", "  "])
        .current_dir(tmp.path())
        .output()
        .expect("run krok add");
    assert!(!output.status.success());
    assert!(!tmp.path().join(".git/krok-config.yml").exists());
}

#[test]
fn add_without_a_command_fails() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let output = Command::new(krok_bin())
        .args(["add", "pre-commit"])
        .current_dir(repo)
        .output()
        .expect("failed to execute krok");

    assert!(
        !output.status.success(),
        "add without a command should fail; stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn info_silent_without_krok_debug() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let output = Command::new(krok_bin())
        .args(["add", "pre-commit", "echo hi"])
        .current_dir(repo)
        .env_remove("KROK_DEBUG")
        .output()
        .expect("failed to execute krok");

    assert!(
        output.status.success(),
        "krok add failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.trim().is_empty(),
        "expected no stdout without KROK_DEBUG, got: {stdout}"
    );
}

#[test]
fn debug_output_goes_to_stderr() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let output = Command::new(krok_bin())
        .args(["add", "pre-commit", "echo hi"])
        .current_dir(repo)
        .env("KROK_DEBUG", "1")
        .output()
        .expect("failed to execute krok");

    assert!(
        output.status.success(),
        "krok add failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("added job"), "{stderr}");
}

#[test]
fn add_preserves_existing_non_krok_hook() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let hooks_dir = repo.join(".git").join("hooks");
    std::fs::create_dir_all(&hooks_dir).expect("create hooks dir");

    let existing_hook = hooks_dir.join("pre-commit");
    let existing_content = "#!/usr/bin/env bash\necho 'original hook'\n";
    std::fs::write(&existing_hook, existing_content).expect("write existing hook");

    run_krok(repo, &["add", "pre-commit", "echo new"]);

    let preserved = repo
        .join(".git")
        .join("krok")
        .join("pre-commit")
        .join("existing");
    assert!(
        preserved.exists(),
        "preserved hook file not found at {}",
        preserved.display()
    );
    let preserved_content = std::fs::read_to_string(&preserved).expect("read preserved hook");
    assert_eq!(
        preserved_content, existing_content,
        "preserved hook content does not match original"
    );

    let config =
        std::fs::read_to_string(repo.join(".git").join("krok-config.yml")).expect("read config");
    let value: yaml_serde::Value = yaml_serde::from_str(&config).expect("parse yaml");
    let jobs = value
        .get("hooks")
        .and_then(|h| h.get("pre-commit"))
        .and_then(|j| j.as_sequence())
        .expect("hooks.pre-commit must be a sequence");

    assert!(
        jobs.len() >= 2,
        "expected at least 2 jobs (preserved + new), got: {config}"
    );
    let first = &jobs[0];
    assert_eq!(
        first.get("key").and_then(|k| k.as_str()),
        Some("existing-hook"),
        "preserved hook should be registered as the first job: {config}"
    );

    // Wrapper at .git/hooks/pre-commit should now be the krok wrapper, not the original.
    let wrapper_content = std::fs::read_to_string(&existing_hook).expect("read wrapper");
    assert!(
        wrapper_content.contains("krok run"),
        "wrapper should now invoke krok run, got: {wrapper_content}"
    );
}

#[test]
fn run_does_not_append_hook_arguments_to_user_jobs() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    run_krok(repo, &["add", "commit-msg", "echo fixed > captured"]);
    run_krok(repo, &["run", "commit-msg", "message file"]);
    assert_eq!(
        std::fs::read_to_string(repo.join("captured"))
            .unwrap()
            .trim(),
        "fixed"
    );
}

#[test]
fn compound_commands_can_select_a_hook_argument() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    run_krok(
        repo,
        &[
            "add",
            "pre-push",
            r#"if test "$1" = origin; then echo "$2" > captured; fi"#,
        ],
    );
    run_krok(repo, &["run", "pre-push", "origin", "remote path"]);
    assert_eq!(
        std::fs::read_to_string(repo.join("captured"))
            .unwrap()
            .trim(),
        "remote path"
    );
}

#[test]
fn preserved_hook_receives_all_arguments_once() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    write_script(
        &repo.join(".git/hooks/pre-push"),
        r#"printf '[%s]' "$@" > captured"#,
    );
    run_krok(repo, &["add", "pre-push", "true"]);
    run_krok(repo, &["run", "pre-push", "origin", "remote path"]);
    assert_eq!(
        std::fs::read_to_string(repo.join("captured")).unwrap(),
        "[origin][remote path]"
    );
}

#[test]
fn run_replays_hook_input_even_when_a_job_ignores_it() {
    check_hook_input("pre-push", true);
}

#[test]
fn run_leaves_bidirectional_hook_input_shared() {
    check_hook_input("proc-receive", false);
}

fn check_hook_input(hook: &str, replay: bool) {
    use std::fs;

    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    let input = b"old new refs/heads/main\n".repeat(65536);
    fs::write(repo.join("input"), &input).expect("write hook input");
    for cmd in ["true", "cat > first", "cat > second"] {
        run_krok(repo, &["add", hook, cmd]);
    }

    let status = Command::new(krok_bin())
        .args(["run", hook])
        .current_dir(repo)
        .stdin(fs::File::open(repo.join("input")).expect("open hook input"))
        .status()
        .expect("run hook");
    assert!(status.success());
    let first = fs::read(repo.join("first")).expect("read first");
    let second = fs::read(repo.join("second")).expect("read second");
    assert!(first == input);
    if replay {
        assert!(
            second == input,
            "second reader received {} bytes",
            second.len()
        );
    } else {
        assert!(second.is_empty());
    }
}

#[test]
fn run_executes_a_script_of_the_repository() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    // The form the readme suggests: a path relative to the repository root,
    // which is the directory git fires hooks from.
    let marker = repo.join("script-ran.txt");
    write_script(
        &repo.join("scripts").join("check.sh"),
        &format!("echo ran > {}", fwd_slash(&marker)),
    );

    run_krok(repo, &["add", "commit-msg", "./scripts/check.sh"]);
    run_krok(repo, &["run", "commit-msg"]);

    assert!(
        marker.exists(),
        "a job holding a path relative to the repository root did not run"
    );
}

#[test]
fn run_starts_jobs_at_the_repository_root() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    run_krok(repo, &["add", "pre-commit", "echo here > from-job.txt"]);

    let subdir = repo.join("deep").join("sub");
    std::fs::create_dir_all(&subdir).expect("create subdir");
    run_krok(&subdir, &["run", "pre-commit"]);

    assert!(
        repo.join("from-job.txt").exists(),
        "the job did not start at the repository root"
    );
    assert!(
        !subdir.join("from-job.txt").exists(),
        "the job started in the directory krok was invoked from"
    );
}

#[test]
fn run_exports_the_repository_root_and_the_hooks_directory() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    // The job's own exit code carries the assertion: run_krok requires success.
    run_krok(
        repo,
        &[
            "add",
            "pre-commit",
            "test -d \"$KROK_REPO_ROOT/.git\" && test -f \"$KROK_HOOKS_DIR/pre-commit\"",
        ],
    );
    run_krok(repo, &["run", "pre-commit"]);
}

#[test]
fn preserved_foreign_hook_runs() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let marker = repo.join("foreign-ran.txt");
    write_script(
        &repo.join(".git").join("hooks").join("pre-commit"),
        &format!("echo ran > {}", fwd_slash(&marker)),
    );

    run_krok(repo, &["add", "pre-commit", "true"]);
    run_krok(repo, &["run", "pre-commit"]);

    assert!(
        marker.exists(),
        "the hook krok took over from was registered but never ran"
    );
}

#[cfg(unix)]
#[test]
fn unix_backslashes_survive_in_preserved_hooks_and_job_paths() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path().join(r"my\project");
    std::fs::create_dir(&repo).unwrap();
    git_init(&repo);
    write_script(&repo.join(".git/hooks/pre-commit"), "echo ran > preserved");
    run_krok(
        &repo,
        &[
            "add",
            "pre-commit",
            r#"test "$KROK_REPO_ROOT" -ef . &&
        test "$KROK_GIT_DIR" -ef .git &&
        test "$KROK_HOOKS_DIR" -ef .git/hooks"#,
        ],
    );

    run_krok(&repo, &["run", "pre-commit"]);
    assert!(repo.join("preserved").exists());
}

// The command registered for a preserved hook is quoted, and a quoted command
// is what windows hands to sh least reliably. A repository whose path holds a
// space is the case that needs the quotes in the first place.
#[test]
fn preserved_foreign_hook_runs_from_a_path_holding_a_space() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path().join("my repo dir");
    std::fs::create_dir_all(&repo).expect("create repo directory");
    git_init(&repo);

    let marker = repo.join("foreign-ran.txt");
    write_script(
        &repo.join(".git").join("hooks").join("pre-commit"),
        &format!("echo ran > \"{}\"", fwd_slash(&marker)),
    );

    run_krok(&repo, &["add", "pre-commit", "true"]);
    run_krok(&repo, &["run", "pre-commit"]);

    assert!(
        marker.exists(),
        "the preserved hook did not run from a path holding a space"
    );
}

#[test]
fn preserved_foreign_hook_of_an_older_config_runs() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let marker = repo.join("legacy-ran.txt");
    write_script(
        &repo.join(".git").join("hooks").join("pre-commit"),
        &format!("echo ran > {}", fwd_slash(&marker)),
    );
    run_krok(repo, &["add", "pre-commit", "true"]);

    // Back into the shape krok used to leave: the file under the hooks
    // directory, named by a bare path read against it.
    let legacy_dir = repo.join(".git").join("hooks").join("pre-commit-hooks");
    std::fs::create_dir_all(&legacy_dir).expect("create legacy directory");
    std::fs::rename(
        repo.join(".git")
            .join("krok")
            .join("pre-commit")
            .join("existing"),
        legacy_dir.join("existing-pre-commit"),
    )
    .expect("move the preserved hook to where an older krok left it");

    let config_path = repo.join(".git").join("krok-config.yml");
    let config = std::fs::read_to_string(&config_path).expect("read config");
    let legacy = config.replace(
        "\"$KROK_GIT_DIR/krok/pre-commit/existing\" \"$@\"",
        "pre-commit-hooks/existing-pre-commit",
    );
    assert_ne!(legacy, config, "the config to rewrite was not found");
    std::fs::write(&config_path, &legacy).expect("write legacy config");

    run_krok(repo, &["add", "pre-commit", "true"]);
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), legacy);
    run_krok(repo, &["run", "pre-commit"]);

    assert!(
        marker.exists(),
        "a config written by an earlier krok stopped working"
    );
}

// core.hooksPath is not krok's to react to. Something else - Husky running
// `husky install` from a build step, say - may set it after krok installed;
// krok keeps using .git/hooks regardless, so a preserved hook kept there
// keeps resolving.
#[test]
fn a_preserved_hook_outlives_core_hooks_path_changing() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let marker = repo.join("foreign-ran.txt");
    write_script(
        &repo.join(".git").join("hooks").join("pre-commit"),
        &format!("echo ran > {}", fwd_slash(&marker)),
    );
    run_krok(repo, &["add", "pre-commit", "true"]);

    git(repo, &["config", "core.hooksPath", "my-hooks"]);

    run_krok(repo, &["run", "pre-commit"]);

    assert!(
        marker.exists(),
        "the preserved hook was lost when core.hooksPath moved"
    );
}

#[test]
fn run_forwards_a_hook_argument_holding_a_space_whole() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let seen = repo.join("seen.txt");
    write_script(&repo.join("show.sh"), "printf '[%s]\\n' \"$@\"");
    run_krok(
        repo,
        &[
            "add",
            "commit-msg",
            &format!("./show.sh \"$@\" > {}", fwd_slash(&seen)),
        ],
    );

    run_krok(repo, &["run", "commit-msg", "my file.txt"]);

    let content = std::fs::read_to_string(&seen).expect("read seen file");
    assert_eq!(
        content.lines().collect::<Vec<_>>(),
        vec!["[my file.txt]"],
        "the argument did not arrive whole: {content}"
    );
}

#[test]
fn a_hook_argument_is_not_read_as_shell_syntax() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    run_krok(repo, &["add", "commit-msg", r#"true "$@""#]);

    run_krok(repo, &["run", "commit-msg", "; echo pwned > pwned.txt"]);

    assert!(
        !repo.join("pwned.txt").exists(),
        "a hook argument was read as shell syntax"
    );
}

#[test]
fn add_from_a_linked_worktree_reaches_the_shared_git_directory() {
    let tmp = TempDir::new().expect("tempdir");
    let main = tmp.path().join("main");
    std::fs::create_dir_all(&main).expect("create main checkout");
    git_init_with_a_commit(&main);

    let worktree = tmp.path().join("wt");
    git(
        &main,
        &["worktree", "add", "-q", &worktree.to_string_lossy()],
    );

    run_krok(
        &worktree,
        &["add", "pre-commit", "echo here > from-job.txt"],
    );

    // Worktrees share one hooks directory and one config, both belonging to the
    // git directory of the main checkout.
    assert!(
        main.join(".git").join("hooks").join("pre-commit").exists(),
        "the wrapper was not written to the shared hooks directory"
    );
    assert!(
        main.join(".git").join("krok-config.yml").exists(),
        "the config was not written to the shared git directory"
    );

    run_krok(&worktree, &["run", "pre-commit"]);

    assert!(
        worktree.join("from-job.txt").exists(),
        "the job did not start at the top level of the worktree"
    );
}

#[test]
fn add_inside_a_submodule_reaches_the_git_directory_of_the_module() {
    let tmp = TempDir::new().expect("tempdir");

    let library = tmp.path().join("library");
    std::fs::create_dir_all(&library).expect("create library");
    git_init_with_a_commit(&library);

    let superproject = tmp.path().join("superproject");
    std::fs::create_dir_all(&superproject).expect("create superproject");
    git_init_with_a_commit(&superproject);
    git(
        &superproject,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &library.to_string_lossy(),
            "vendor/library",
        ],
    );

    let submodule = superproject.join("vendor").join("library");
    run_krok(&submodule, &["add", "pre-commit", "echo hi"]);

    let module_git_dir = superproject
        .join(".git")
        .join("modules")
        .join("vendor")
        .join("library");
    assert!(
        module_git_dir.join("hooks").join("pre-commit").exists(),
        "the wrapper was not written to the git directory of the submodule"
    );
    assert!(
        module_git_dir.join("krok-config.yml").exists(),
        "the config was not written to the git directory of the submodule"
    );
}

// krok owns .git/hooks unconditionally. Writing the wrapper wherever
// core.hooksPath points instead would mean writing into a directory something
// else - Husky, say - may have put under version control.

#[test]
fn add_and_recover_warn_only_when_git_uses_another_hooks_directory() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    git_init(repo);
    let sub = repo.join("sub");
    std::fs::create_dir(&sub).unwrap();
    for path in ["custom-hooks", ".git/hooks"] {
        git(repo, &["config", "core.hooksPath", path]);
        for args in [
            &["add", "pre-commit", "true"][..],
            &["recover", "pre-commit"],
        ] {
            let output = Command::new(krok_bin())
                .args(args)
                .current_dir(&sub)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                stderr.contains("core.hooksPath"),
                path == "custom-hooks",
                "{stderr}"
            );
            if path == "custom-hooks" {
                assert!(
                    stderr.contains(path) && stderr.contains("pre-commit"),
                    "{stderr}"
                );
            }
        }
    }
    assert!(repo.join(".git/hooks/pre-commit").exists());
    assert!(!repo.join("custom-hooks").exists());
}

#[test]
fn add_ignores_core_hooks_path() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    git(repo, &["config", "core.hooksPath", "my-hooks"]);

    run_krok(repo, &["add", "pre-commit", "echo hi"]);

    assert!(
        repo.join(".git").join("hooks").join("pre-commit").exists(),
        "the wrapper was not written to .git/hooks"
    );
    assert!(
        !repo.join("my-hooks").join("pre-commit").exists(),
        "the wrapper was written to core.hooksPath's directory as well"
    );
}

#[cfg(unix)]
#[test]
fn add_restores_execute_permissions() {
    check_execute_permissions(&["add", "pre-commit", "echo hi"], 0o640, 0o751);
}

#[cfg(unix)]
#[test]
fn recover_restores_execute_permissions() {
    let stdout = check_execute_permissions(&["recover", "pre-commit"], 0o640, 0o751);
    assert!(
        stdout.contains("restored execute permissions for 'pre-commit'"),
        "{stdout}"
    );
}

#[cfg(unix)]
#[test]
fn add_preserves_owner_only_execute_permissions() {
    check_execute_permissions(&["add", "pre-commit", "echo hi"], 0o700, 0o700);
}

#[cfg(unix)]
#[test]
fn recover_preserves_owner_only_execute_permissions() {
    let stdout = check_execute_permissions(&["recover", "pre-commit"], 0o700, 0o700);
    assert!(stdout.contains("up to date"), "{stdout}");
}

#[cfg(unix)]
fn check_execute_permissions(args: &[&str], initial: u32, expected: u32) -> String {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::UNIX_EPOCH;

    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    run_krok(repo, &["add", "pre-commit", "echo hi"]);
    let wrapper = repo.join(".git/hooks/pre-commit");
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(initial)).expect("set hook mode");
    fs::File::open(&wrapper)
        .unwrap()
        .set_modified(UNIX_EPOCH)
        .unwrap();

    let output = Command::new(krok_bin())
        .args(args)
        .current_dir(repo)
        .output()
        .expect("run krok");
    assert!(output.status.success(), "{output:?}");
    let metadata = fs::metadata(&wrapper).expect("wrapper metadata");
    assert_eq!(metadata.permissions().mode() & 0o777, expected);
    assert_eq!(metadata.modified().unwrap(), UNIX_EPOCH);
    String::from_utf8(output.stdout).expect("stdout")
}

#[test]
fn duplicate_add_and_recover_repair_missing_wrappers_without_rewriting_config() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    let path = repo.join(".git/krok-config.yml");
    let original = "# keep this comment\nhooks:\n  pre-commit:\n  - key: check\n    cmd: echo hi\n";
    std::fs::write(&path, original).unwrap();
    let hook = repo.join(".git/hooks/pre-commit");

    run_krok(repo, &["add", "pre-commit", "echo hi"]);
    let installed = std::fs::read(&hook).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

    std::fs::remove_file(&hook).unwrap();
    run_krok(repo, &["recover", "pre-commit"]);
    assert_eq!(std::fs::read(hook).unwrap(), installed);
    assert_eq!(std::fs::read_to_string(path).unwrap(), original);
}

#[test]
fn recover_aligned_is_noop() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    run_krok(repo, &["add", "pre-commit", "echo hi"]);
    let wrapper = repo.join(".git").join("hooks").join("pre-commit");
    let before = std::fs::read_to_string(&wrapper).expect("read wrapper");

    let output = Command::new(krok_bin())
        .args(["recover", "pre-commit"])
        .current_dir(repo)
        .env_remove("KROK_DEBUG")
        .output()
        .expect("failed to execute krok");
    assert!(
        output.status.success(),
        "krok recover failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let after = std::fs::read_to_string(&wrapper).expect("read wrapper");
    assert_eq!(before, after, "wrapper changed on no-op recover");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("up to date"),
        "notice not visible on stdout (without KROK_DEBUG), got: {stdout}"
    );
}

#[test]
fn recover_writes_wrapper_when_missing() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    run_krok(repo, &["add", "pre-commit", "echo hi"]);
    let wrapper = repo.join(".git").join("hooks").join("pre-commit");
    std::fs::remove_file(&wrapper).expect("remove wrapper");

    let output = Command::new(krok_bin())
        .args(["recover", "pre-commit"])
        .current_dir(repo)
        .output()
        .expect("failed to execute krok");
    assert!(
        output.status.success(),
        "krok recover failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(wrapper.exists(), "wrapper not restored");
    let content = std::fs::read_to_string(&wrapper).expect("read wrapper");
    assert!(
        content.contains("exec krok run pre-commit"),
        "wrapper content unexpected: {content}"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("wrote wrapper"), "stdout: {stdout}");
}

#[test]
fn recover_replaces_drifted_krok_wrapper() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    run_krok(repo, &["add", "pre-commit", "echo hi"]);
    let wrapper = repo.join(".git").join("hooks").join("pre-commit");

    // Earlier wrappers used bash instead of sh.
    let drifted =
        "#!/usr/bin/env bash\n# git hook manager wrapper\nexec krok run pre-commit \"$@\"\n";
    std::fs::write(&wrapper, drifted).expect("write drifted wrapper");

    let output = Command::new(krok_bin())
        .args(["recover", "pre-commit"])
        .current_dir(repo)
        .output()
        .expect("failed to execute krok");
    assert!(
        output.status.success(),
        "krok recover failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let after = std::fs::read_to_string(&wrapper).expect("read wrapper");
    assert_ne!(after, drifted, "drifted content not replaced");
    assert!(
        after.contains("exec krok run pre-commit"),
        "wrapper content unexpected: {after}"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("replaced outdated"), "stdout: {stdout}");
}

#[cfg(unix)]
#[test]
fn add_and_recover_refuse_symlink_hooks() {
    use std::fs;
    use std::os::unix::fs::symlink;

    for args in [
        &["add", "pre-commit", "echo new"][..],
        &["recover", "pre-commit"],
    ] {
        for dangling in [false, true] {
            let tmp = TempDir::new().expect("tempdir");
            let repo = tmp.path();
            git_init(repo);
            let hook = repo.join(".git/hooks/pre-commit");
            let target = repo.join("shared-hook");
            let config = repo.join(".git/krok-config.yml");
            if args[0] == "recover" {
                run_krok(repo, &["add", "pre-commit", "echo old"]);
                fs::remove_file(&hook).expect("remove wrapper");
            }
            let before = fs::read(&config).ok();
            if !dangling {
                fs::write(&target, "echo shared").expect("write target");
            }
            symlink(&target, &hook).expect("link hook");

            let output = Command::new(krok_bin())
                .args(args)
                .current_dir(repo)
                .output()
                .expect("run krok");
            assert!(!output.status.success(), "{args:?}, dangling={dangling}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.contains("symlink") && stderr.contains("pre-commit"),
                "{stderr}"
            );
            assert_eq!(fs::read_link(&hook).expect("read link"), target);
            if dangling {
                assert!(!target.exists());
            } else {
                assert_eq!(fs::read(&target).expect("read target"), b"echo shared");
            }
            assert_eq!(fs::read(&config).ok(), before);
            assert!(!repo.join(".git/krok/pre-commit/existing").exists());
        }
    }
}

#[test]
fn add_and_recover_refuse_to_overwrite_a_preserved_hook() {
    use std::fs;

    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    let hook = repo.join(".git/hooks/pre-commit");
    let saved = repo.join(".git/krok/pre-commit/existing");
    let config = repo.join(".git/krok-config.yml");
    fs::write(&hook, "echo original").expect("write original hook");
    run_krok(repo, &["add", "pre-commit", "echo old"]);
    let before = fs::read(&config).expect("read config");
    fs::write(&hook, "echo replacement").expect("replace wrapper");

    for args in [
        &["add", "pre-commit", "echo new"][..],
        &["recover", "pre-commit"],
    ] {
        let output = Command::new(krok_bin())
            .args(args)
            .current_dir(repo)
            .output()
            .expect("run krok");
        assert!(!output.status.success(), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr).replace('\\', "/");
        assert!(
            stderr.contains("refusing to overwrite")
                && stderr.contains(".git/hooks/pre-commit")
                && stderr.contains(".git/krok/pre-commit/existing"),
            "{stderr}"
        );
        assert_eq!(fs::read(&saved).expect("read backup"), b"echo original");
        assert_eq!(fs::read(&hook).expect("read hook"), b"echo replacement");
        assert_eq!(fs::read(&config).expect("read config"), before);
    }
}

#[test]
fn add_preserves_a_hook_with_extra_text_on_the_marker_line() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    let foreign = b"#!/bin/sh\n# git hook manager wrapper notes for maintainers\necho original\n";
    std::fs::write(repo.join(".git/hooks/pre-commit"), foreign).expect("write hook");

    run_krok(repo, &["add", "pre-commit", "echo hi"]);

    let saved = std::fs::read(repo.join(".git/krok/pre-commit/existing")).expect("read backup");
    assert_eq!(saved, foreign);
}

#[test]
fn add_preserves_non_utf8_hook() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    let foreign = b"#!/bin/sh\n# \xff\nexit 0\n";
    std::fs::write(repo.join(".git/hooks/pre-commit"), foreign).expect("write hook");

    run_krok(repo, &["add", "pre-commit", "echo hi"]);

    let saved = std::fs::read(repo.join(".git/krok/pre-commit/existing")).expect("read backup");
    assert_eq!(saved, foreign);
}

#[test]
fn recover_preserves_hook_mentioning_marker_outside_header() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    run_krok(repo, &["add", "pre-commit", "echo hi"]);
    let foreign = b"#!/bin/sh\necho hello\n# git hook manager wrapper\n";
    std::fs::write(repo.join(".git/hooks/pre-commit"), foreign).expect("write hook");

    run_krok(repo, &["recover", "pre-commit"]);

    let saved = std::fs::read(repo.join(".git/krok/pre-commit/existing")).expect("read backup");
    assert_eq!(saved, foreign);
}

#[cfg(unix)]
#[test]
fn config_updates_preserve_permissions_across_different_umasks() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    git_init(repo);
    let path = repo.join(".git/krok-config.yml");
    let add = |mask: &str, cmd: &str| {
        let output = Command::new("sh")
            .args(["-c", r#"umask "$0" && exec "$@""#, mask])
            .arg(krok_bin())
            .args(["add", "pre-commit", cmd])
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        fs::metadata(&path).unwrap().permissions().mode() & 0o777
    };

    assert_eq!(add("077", "echo first"), 0o600);
    assert_eq!(add("022", "echo second"), 0o600);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    assert_eq!(add("077", "echo third"), 0o640);
}

#[cfg(unix)]
#[test]
fn failed_config_write_leaves_no_partial_file() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    git_init(repo);
    run_krok(repo, &["add", "pre-commit", "true"]);
    let config = repo.join(".git/krok-config.yml");
    let before = std::fs::read(&config).unwrap();

    // Limit only the child and let write return an error instead of killing it.
    let output = Command::new("sh")
        .args(["-c", r#"trap '' XFSZ && ulimit -f 1 && exec "$@""#, "sh"])
        .arg(krok_bin())
        .args(["add", "pre-commit", &"x".repeat(4096)])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("failed to write config"), "{stderr}");
    assert_eq!(std::fs::read(config).unwrap(), before);
    assert!(!std::fs::read_dir(repo.join(".git")).unwrap().any(|entry| {
        entry
            .unwrap()
            .path()
            .extension()
            .is_some_and(|ext| ext == "tmp")
    }));
}

#[test]
fn concurrent_adds_keep_every_job() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    let commands: Vec<_> = (0..16).map(|i| format!("echo {i}")).collect();
    let children: Vec<_> = commands
        .iter()
        .map(|cmd| {
            Command::new(krok_bin())
                .args(["add", "pre-commit", cmd])
                .current_dir(repo)
                .spawn()
                .expect("start krok add")
        })
        .collect();
    for mut child in children {
        assert!(child.wait().expect("wait for krok add").success());
    }

    let config = std::fs::read_to_string(repo.join(".git/krok-config.yml")).expect("read config");
    let value: yaml_serde::Value = yaml_serde::from_str(&config).expect("parse yaml");
    let jobs = value["hooks"]["pre-commit"].as_sequence().expect("jobs");
    assert_eq!(jobs.len(), commands.len(), "{config}");
    for cmd in commands {
        assert!(
            jobs.iter().any(|job| job["cmd"].as_str() == Some(&cmd)),
            "{config}"
        );
    }
}

#[test]
fn replacing_a_hook_leaves_other_links_to_the_original_intact() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    let hook = repo.join(".git/hooks/pre-commit");
    write_script(&hook, "echo original");
    let original = std::fs::read(&hook).unwrap();
    let shared = repo.join("shared-hook");
    std::fs::hard_link(&hook, &shared).unwrap();

    run_krok(repo, &["add", "pre-commit", "true"]);

    assert_eq!(std::fs::read(shared).unwrap(), original);
    assert_ne!(std::fs::read(hook).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn add_keeps_the_foreign_hook_when_saving_fails() {
    check_failed_preservation(
        &["add", "pre-commit", "echo new >> order"],
        "original\nnew\n",
    );
}

#[cfg(unix)]
#[test]
fn recover_keeps_the_foreign_hook_when_saving_fails() {
    check_failed_preservation(&["recover", "pre-commit"], "original\nold\n");
}

#[cfg(unix)]
fn check_failed_preservation(args: &[&str], expected: &str) {
    for blocked in ["krok-config.yml", "hooks/.krok+wrapper"] {
        check_install_retry(args, expected, blocked);
    }
}

#[cfg(unix)]
fn check_install_retry(args: &[&str], expected: &str, blocked: &str) {
    use std::fs;

    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    if args[0] == "recover" {
        run_krok(repo, &["add", "pre-commit", "echo old >> order"]);
    }
    let hook = repo.join(".git/hooks/pre-commit");
    let config = repo.join(".git/krok-config.yml");
    let saved = repo.join(".git/krok/pre-commit/existing");
    write_script(&hook, "echo original >> order");
    let original = fs::read(&hook).unwrap();
    let before = fs::read(&config).ok();

    // Block the temporary path. exec keeps the shell's PID.
    let output = Command::new("sh")
        .args(["-c", r#"mkdir ".git/$0.$$.tmp" && exec "$@""#, blocked])
        .arg(krok_bin())
        .args(args)
        .current_dir(repo)
        .output()
        .expect("run krok");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains(blocked));
    assert_eq!(fs::read(&hook).unwrap(), original);
    assert_eq!(fs::read(&config).ok(), before);
    assert!(!saved.exists());
    assert!(
        Command::new(&hook)
            .current_dir(repo)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        fs::read_to_string(repo.join("order")).unwrap(),
        "original\n"
    );
    fs::remove_file(repo.join("order")).unwrap();

    run_krok(repo, args);
    run_krok(repo, &["run", "pre-commit"]);
    assert_eq!(fs::read(saved).unwrap(), original);
    assert_eq!(fs::read_to_string(repo.join("order")).unwrap(), expected);
}

#[test]
fn add_runs_the_preserved_hook_first() {
    check_preserved_hook_order(
        &["add", "pre-commit", "echo new >> order"],
        "foreign\nold\nnew\n",
    );
}

#[test]
fn recover_runs_the_preserved_hook_first() {
    check_preserved_hook_order(&["recover", "pre-commit"], "foreign\nold\n");
}

fn check_preserved_hook_order(args: &[&str], expected: &str) {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    run_krok(repo, &["add", "pre-commit", "echo old >> order"]);
    write_script(&repo.join(".git/hooks/pre-commit"), "echo foreign >> order");

    run_krok(repo, args);
    run_krok(repo, &["run", "pre-commit"]);

    let order = std::fs::read_to_string(repo.join("order")).expect("read job order");
    assert_eq!(order, expected);
}

#[test]
fn recover_preserves_foreign_hook() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    run_krok(repo, &["add", "pre-commit", "echo hi"]);
    let wrapper = repo.join(".git").join("hooks").join("pre-commit");

    let foreign = "#!/usr/bin/env bash\necho 'someone replaced the wrapper'\n";
    std::fs::write(&wrapper, foreign).expect("write foreign wrapper");

    let output = Command::new(krok_bin())
        .args(["recover", "pre-commit"])
        .current_dir(repo)
        .output()
        .expect("failed to execute krok");
    assert!(
        output.status.success(),
        "krok recover failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let preserved = repo
        .join(".git")
        .join("krok")
        .join("pre-commit")
        .join("existing");
    assert!(preserved.exists(), "preserved file missing");
    let preserved_content = std::fs::read_to_string(&preserved).expect("read preserved");
    assert_eq!(preserved_content, foreign, "preserved content mismatch");

    let after_wrapper = std::fs::read_to_string(&wrapper).expect("read wrapper");
    assert!(
        after_wrapper.contains("exec krok run pre-commit"),
        "wrapper not restored to krok form: {after_wrapper}"
    );

    let config =
        std::fs::read_to_string(repo.join(".git").join("krok-config.yml")).expect("read config");
    let value: yaml_serde::Value = yaml_serde::from_str(&config).expect("parse yaml");
    let jobs = value
        .get("hooks")
        .and_then(|h| h.get("pre-commit"))
        .and_then(|j| j.as_sequence())
        .expect("hooks.pre-commit must be a sequence");
    assert!(
        jobs.iter()
            .any(|j| { j.get("key").and_then(|k| k.as_str()) == Some("existing-hook") }),
        "existing-hook job not registered: {config}"
    );
}

#[test]
fn recover_without_config_entry_fails() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let output = Command::new(krok_bin())
        .args(["recover", "pre-commit"])
        .current_dir(repo)
        .output()
        .expect("failed to execute krok");
    assert!(
        !output.status.success(),
        "recover should fail when hook was never installed"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("never installed") || stderr.contains("nothing to recover"),
        "expected 'nothing to recover' error, got stderr: {stderr}"
    );
}

#[test]
fn config_show_outputs_config_file_content() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    run_krok(repo, &["add", "pre-commit", "echo hi"]);

    let output = Command::new(krok_bin())
        .args(["config", "show"])
        .current_dir(repo)
        .env("KROK_DEBUG", "true")
        .output()
        .expect("failed to execute krok");
    assert!(
        output.status.success(),
        "config show failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let file_content =
        std::fs::read_to_string(repo.join(".git").join("krok-config.yml")).expect("read config");
    assert_eq!(
        stdout.trim_end(),
        file_content.trim_end(),
        "config show output did not match file content"
    );
}

#[test]
fn config_show_without_config_fails() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let output = Command::new(krok_bin())
        .args(["config", "show"])
        .current_dir(repo)
        .output()
        .expect("failed to execute krok");
    assert!(
        !output.status.success(),
        "config show should fail when no config exists"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no config"),
        "expected 'no config' error, got stderr: {stderr}"
    );
}

#[test]
fn config_must_run_from_repo_root() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    run_krok(repo, &["add", "pre-commit", "echo hi"]);

    let subdir = repo.join("sub");
    std::fs::create_dir(&subdir).expect("create subdir");

    let output = Command::new(krok_bin())
        .args(["config", "show"])
        .current_dir(&subdir)
        .output()
        .expect("failed to execute krok");
    assert!(
        !output.status.success(),
        "config show should fail when not at repo root"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("repository root"),
        "expected 'repository root' error, got stderr: {stderr}"
    );
}

#[cfg(unix)]
#[test]
fn config_writers_refuse_valid_and_dangling_symlinks() {
    use std::fs;
    use std::os::unix::fs::symlink;

    for dangling in [false, true] {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        git_init(repo);
        let config = repo.join(".git/krok-config.yml");
        let target = repo.join("shared.yml");
        let hook = repo.join(".git/hooks/pre-commit");
        write_script(&hook, "echo original");
        let original = fs::read(&hook).unwrap();
        let content = "hooks:\n  pre-commit:\n  - key: check\n    cmd: echo hi\n";
        if !dangling {
            fs::write(&target, content).unwrap();
        }
        symlink(&target, &config).unwrap();

        for args in [
            &["add", "pre-commit", "true"][..],
            &["recover", "pre-commit"],
            &["config", "edit"],
        ] {
            let output = Command::new(krok_bin())
                .args(args)
                .current_dir(repo)
                .env("GIT_EDITOR", "touch editor-ran")
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{args:?} succeeded");
            assert!(
                stderr.contains("symlink") && stderr.contains("krok-config.yml"),
                "{args:?}: {stderr}"
            );
            assert_eq!(fs::read_link(&config).unwrap(), target);
            assert_eq!(fs::read(&hook).unwrap(), original);
            assert!(!repo.join("editor-ran").exists());
            assert!(!repo.join(".git/krok/pre-commit/existing").exists());
            if dangling {
                assert!(!target.exists());
            } else {
                assert_eq!(fs::read_to_string(&target).unwrap(), content);
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn read_only_commands_follow_a_config_symlink() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    git_init(repo);
    let target = repo.join("shared.yml");
    std::fs::write(
        &target,
        "hooks:\n  pre-commit:\n  - key: check\n    cmd: echo ran > marker\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(target, repo.join(".git/krok-config.yml")).unwrap();

    run_krok(repo, &["config", "show"]);
    run_krok(repo, &["config", "path"]);
    run_krok(repo, &["run", "pre-commit"]);
    assert!(repo.join("marker").exists());
}

#[test]
fn config_path_prints_config_path() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    run_krok(repo, &["add", "pre-commit", "echo hi"]);

    let output = Command::new(krok_bin())
        .args(["config", "path"])
        .current_dir(repo)
        .env_remove("KROK_DEBUG")
        .output()
        .expect("failed to execute krok");
    assert!(
        output.status.success(),
        "config path failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let printed = Path::new(stdout.trim_end());
    let expected = repo.join(".git").join("krok-config.yml");

    // Compared as the file system resolves them, not as text. One directory can
    // be spelled in more than one way: on macos a temporary directory is handed
    // out below /var, which is a symlink to /private/var, and the getcwd of the
    // process krok runs in answers with the second. Canonicalising both also
    // asks that what was printed exists, which is the point of the command.
    assert_eq!(
        std::fs::canonicalize(printed).expect("the printed path names a file"),
        std::fs::canonicalize(&expected).expect("the expected path names a file"),
        "config path printed {} rather than {}",
        printed.display(),
        expected.display()
    );
}

#[test]
fn config_path_without_config_fails() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let output = Command::new(krok_bin())
        .args(["config", "path"])
        .current_dir(repo)
        .output()
        .expect("failed to execute krok");
    assert!(
        !output.status.success(),
        "config path should fail when no config exists"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no config"),
        "expected 'no config' error, got stderr: {stderr}"
    );
}

#[test]
fn config_path_must_run_from_repo_root() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let subdir = repo.join("sub");
    std::fs::create_dir(&subdir).expect("create subdir");

    let output = Command::new(krok_bin())
        .args(["config", "path"])
        .current_dir(&subdir)
        .output()
        .expect("failed to execute krok");
    assert!(
        !output.status.success(),
        "config path should fail when not at repo root"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("repository root"),
        "expected 'repository root' error, got stderr: {stderr}"
    );
}

#[test]
fn config_edit_holds_the_writer_lock_until_the_editor_exits() {
    use std::io::{BufRead, BufReader, ErrorKind};
    use std::process::Stdio;

    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    run_krok(repo, &["add", "pre-commit", "echo old"]);
    write_script(
        &repo.join("editor.sh"),
        r#"sed 's/echo old/echo edited/' "$1" > snapshot
echo ready
read answer
mv snapshot "$1""#,
    );
    let mut edit = Command::new(krok_bin())
        .args(["config", "edit"])
        .current_dir(repo)
        .env_remove("KROK_DEBUG")
        .env("GIT_EDITOR", "sh editor.sh")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start editor");
    let mut output = BufReader::new(edit.stdout.take().unwrap());
    let mut ready = String::new();
    output.read_line(&mut ready).unwrap();
    assert_eq!(ready.trim(), "ready");

    let file = std::fs::File::options()
        .read(true)
        .write(true)
        .open(repo.join(".git/krok-config.lock"))
        .unwrap();
    let mut lock = fd_lock::RwLock::new(file);
    let blocked = lock.try_write().err().map(|err| err.kind());
    let mut add = Command::new(krok_bin())
        .args(["add", "pre-commit", "echo new"])
        .current_dir(repo)
        .spawn()
        .expect("start concurrent add");

    // Closing stdin lets the editor save its snapshot.
    drop(edit.stdin.take());
    assert!(edit.wait().unwrap().success());
    assert!(add.wait().unwrap().success());
    assert_eq!(blocked, Some(ErrorKind::WouldBlock));
    let config = std::fs::read_to_string(repo.join(".git/krok-config.yml")).unwrap();
    assert!(
        config.contains("echo edited") && config.contains("echo new"),
        "{config}"
    );
}

#[cfg(unix)]
#[test]
fn config_edit_preserves_unix_backslashes() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path().join(r"my\project");
    std::fs::create_dir(&repo).unwrap();
    git_init(&repo);
    run_krok(&repo, &["add", "pre-commit", "true"]);

    let output = Command::new(krok_bin())
        .args(["config", "edit"])
        .current_dir(&repo)
        .env("GIT_EDITOR", "test .git/krok-config.yml -ef")
        .output()
        .expect("run config edit");
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn config_edit_passes_the_literal_config_path_after_editor_options() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path().join("repo $KROK_TEST_NAME");
    std::fs::create_dir(&repo).unwrap();
    git_init(&repo);
    run_krok(&repo, &["add", "pre-commit", "echo hi"]);
    write_script(
        &repo.join("editor.sh"),
        r#"test "$#" = 2 && test "$1" = --wait && test "$2" -ef .git/krok-config.yml"#,
    );

    let output = Command::new(krok_bin())
        .args(["config", "edit"])
        .current_dir(&repo)
        .env("KROK_TEST_NAME", "expanded")
        .env("GIT_EDITOR", "sh editor.sh --wait")
        .output()
        .expect("run config edit");
    assert!(output.status.success(), "{output:?}");
}

fn assert_invalid_config(config: &str, expected: &[&str]) {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    git_init(repo);
    let path = repo.join(".git/krok-config.yml");
    std::fs::write(&path, config).unwrap();
    for args in [
        &["run", "pre-commit"][..],
        &["add", "pre-commit", "true"],
        &["recover", "pre-commit"],
        &["config", "edit"],
    ] {
        let output = Command::new(krok_bin())
            .args(args)
            .current_dir(repo)
            .env("GIT_EDITOR", "true")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?} accepted {config}");
        assert!(
            expected.iter().all(|part| stderr.contains(part)),
            "{stderr}"
        );
    }
    assert!(!repo.join("marker").exists());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), config);
    run_krok(repo, &["config", "show"]);
}

#[test]
fn unknown_config_fields_stop_execution_and_rewrites() {
    let base = "hooks:\n  pre-commit:\n  - key: check\n    cmd: echo ran > marker\n";
    for (field, extra) in [("other", "other: 1\n"), ("enabled", "    enabled: false\n")] {
        let config = format!("{base}{extra}");
        assert_invalid_config(&config, &["unknown field", field]);
    }
}

#[test]
fn config_job_keys_must_be_unique_within_each_hook() {
    let first = "hooks:\n  pre-commit:\n  - key: check\n    cmd: echo ran > marker\n";
    let second = "  - key: check\n    cmd: echo second\n";
    assert_invalid_config(
        &format!("{first}{second}"),
        &["duplicate job key", "check", "pre-commit"],
    );

    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    git_init(repo);
    std::fs::write(
        repo.join(".git/krok-config.yml"),
        format!("{first}  pre-push:\n{second}"),
    )
    .unwrap();
    run_krok(repo, &["run", "pre-commit"]);
    assert!(repo.join("marker").exists());
}

#[test]
fn config_rejects_empty_and_whitespace_only_commands() {
    for cmd in ["''", "'   '", r#""\t\n""#] {
        let config = format!("hooks:\n  pre-commit:\n  - key: check\n    cmd: {cmd}\n");
        assert_invalid_config(&config, &["empty command", "check", "pre-commit"]);
    }
}

#[test]
fn config_rejects_invalid_hook_names_even_without_jobs() {
    for name in ["bad hook", "../hooks", "-invalid", ""] {
        let config = format!("hooks:\n  '{name}': []\n");
        assert_invalid_config(&config, &["invalid hook name", &format!("{name:?}")]);
    }
}

#[test]
fn config_edit_reports_invalid_yaml_and_keeps_the_edit() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    git_init(repo);
    run_krok(repo, &["add", "pre-commit", "true"]);
    write_script(&repo.join("edit.sh"), r#"echo 'hooks: [' > "$1""#);
    let output = Command::new(krok_bin())
        .args(["config", "edit"])
        .env("GIT_EDITOR", "sh edit.sh")
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("failed to parse config") && stderr.contains("krok config edit"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join(".git/krok-config.yml"))
            .unwrap()
            .trim(),
        "hooks: ["
    );
}

#[test]
fn config_edit_invokes_git_editor() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    run_krok(repo, &["add", "pre-commit", "echo hi"]);

    let marker = repo.join("editor-ran.txt");
    let marker_str = fwd_slash(&marker);
    let editor = format!("touch {marker_str}");

    let output = Command::new(krok_bin())
        .args(["config", "edit"])
        .current_dir(repo)
        .env("GIT_EDITOR", &editor)
        .output()
        .expect("failed to execute krok");
    assert!(
        output.status.success(),
        "config edit failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        marker.exists(),
        "editor command did not run (marker file missing)"
    );
}

#[test]
fn run_reports_unknown_names_but_allows_empty_and_unconfigured_git_hooks() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    git_init(repo);
    let output = Command::new(krok_bin())
        .args(["run", "pre-comit"])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("pre-comit") && stderr.contains("krok add --force"),
        "{stderr}"
    );

    run_krok(repo, &["run", "pre-commit"]);
    std::fs::write(repo.join(".git/krok-config.yml"), "hooks:\n  custom: []\n").unwrap();
    run_krok(repo, &["run", "custom"]);
}

#[test]
fn add_rejects_unknown_hook_name_by_default() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let output = Command::new(krok_bin())
        .args(["add", "pre-comit", "echo hi"]) // typo: should be pre-commit
        .current_dir(repo)
        .output()
        .expect("failed to execute krok");
    assert!(
        !output.status.success(),
        "add should reject unknown hook name without --force"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("not a known git hook name"),
        "expected validation error, got stderr: {stderr}"
    );
    assert!(
        stderr.contains("--force"),
        "error should mention --force escape hatch, got: {stderr}"
    );

    // Wrapper should not have been written
    let wrapper = repo.join(".git").join("hooks").join("pre-comit");
    assert!(
        !wrapper.exists(),
        "wrapper should not exist when validation fails"
    );
}

#[test]
fn force_does_not_bypass_hook_name_syntax() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    for name in [
        "custom hook",
        "",
        ".",
        "..",
        "-hook",
        "a/b",
        r"a\b",
        "a;b",
        "café",
    ] {
        for action in ["add", "recover", "run"] {
            let mut command = Command::new(krok_bin());
            command.current_dir(repo).arg(action);
            if action != "run" {
                command.arg("--force");
            }
            command.args(["--", name]);
            if action == "add" {
                command.arg("echo hi");
            }
            let output = command.output().expect("run krok");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{action} accepted {name:?}");
            assert!(
                stderr.contains("invalid hook name"),
                "{action} {name:?}: {stderr}"
            );
        }
    }
    assert!(!repo.join(".git/krok-config.yml").exists());
    assert!(!repo.join(".git/hooks/custom hook").exists());
}

#[test]
fn custom_hook_names_allow_letters_digits_dots_underscores_and_hyphens() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);
    let name = "Custom_hook-v2.1";
    run_krok(repo, &["add", "--force", name, "echo ran > marker"]);
    run_krok(repo, &["recover", "--force", name]);
    run_krok(repo, &["run", name]);
    assert!(repo.join("marker").exists());
}

#[test]
fn force_help_explains_custom_hook_syntax() {
    for command in ["add", "recover"] {
        let output = Command::new(krok_bin())
            .args([command, "--help"])
            .output()
            .unwrap();
        let help = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success());
        assert!(
            help.contains("ASCII letters")
                && help.contains("digits")
                && help.contains("hyphens")
                && help.contains("underscores")
                && help.contains("dots"),
            "{help}"
        );
    }
}

#[test]
fn add_accepts_unknown_hook_name_with_force() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    // -f short flag
    run_krok(repo, &["add", "-f", "custom-experimental-hook", "echo hi"]);

    let wrapper = repo
        .join(".git")
        .join("hooks")
        .join("custom-experimental-hook");
    assert!(
        wrapper.exists(),
        "wrapper should exist for custom hook with --force"
    );
    let config =
        std::fs::read_to_string(repo.join(".git").join("krok-config.yml")).expect("read config");
    assert!(
        config.contains("custom-experimental-hook"),
        "config should contain custom hook entry: {config}"
    );
}

#[test]
fn recover_rejects_unknown_hook_name_by_default() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    let output = Command::new(krok_bin())
        .args(["recover", "pre-comit"])
        .current_dir(repo)
        .output()
        .expect("failed to execute krok");
    assert!(
        !output.status.success(),
        "recover should reject unknown hook name without --force"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("not a known git hook name"),
        "expected validation error, got stderr: {stderr}"
    );
}

#[test]
fn recover_accepts_unknown_hook_name_with_force() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();
    git_init(repo);

    // Bootstrap: install a custom hook via add --force, so config has an entry
    run_krok(
        repo,
        &["add", "--force", "custom-experimental-hook", "echo hi"],
    );

    // Delete the wrapper, then recover with --force (config entry exists)
    let wrapper = repo
        .join(".git")
        .join("hooks")
        .join("custom-experimental-hook");
    std::fs::remove_file(&wrapper).expect("remove wrapper");

    run_krok(repo, &["recover", "--force", "custom-experimental-hook"]);

    assert!(
        wrapper.exists(),
        "wrapper should have been restored by recover --force"
    );
}
