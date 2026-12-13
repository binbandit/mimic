//! Tests for `mimic apply --only/--skip` section scoping and orphaned
//! target cleanup.

use predicates::prelude::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;

struct Fixture {
    temp: TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            temp: TempDir::new().unwrap(),
        }
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.temp.path().join(name)
    }

    /// Config with one dotfile and one command hook that creates a marker file.
    fn write_config_with_hook(&self) -> std::path::PathBuf {
        let source = self.path("zshrc");
        fs::write(&source, "export EDITOR=vim\n").unwrap();

        let config_path = self.path("config.toml");
        let config = format!(
            r#"
[[dotfiles]]
source = "{}"
target = "{}"

[[hooks]]
type = "command"
name = "marker"
command = "touch {}"
on_failure = "continue"
"#,
            source.display(),
            self.path(".zshrc").display(),
            self.path("hook_ran").display()
        );
        fs::write(&config_path, config).unwrap();
        config_path
    }

    fn command(&self, subcommand: &str, config: &std::path::Path) -> assert_cmd::Command {
        let mut cmd = assert_cmd::cargo_bin_cmd!("mimic");
        cmd.env("HOME", self.temp.path())
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.temp.path().display()),
            )
            .arg(subcommand)
            .arg("--config")
            .arg(config)
            .arg("--state")
            .arg(self.path("state.toml"));
        cmd
    }

    fn apply(&self, config: &std::path::Path, extra_args: &[&str]) -> assert_cmd::assert::Assert {
        self.command("apply", config)
            .arg("--yes")
            .args(extra_args)
            .assert()
    }

    fn executable(&self, name: &str, script: &str) {
        let path = self.path(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn test_apply_only_dotfiles_skips_hooks() {
    let fx = Fixture::new();
    let config = fx.write_config_with_hook();

    fx.apply(&config, &["--only", "dotfiles"]).success();

    assert!(fx.path(".zshrc").is_symlink(), "dotfile should be linked");
    assert!(!fx.path("hook_ran").exists(), "hook must not run");
}

#[test]
fn test_apply_only_hooks_runs_hooks_without_linking() {
    let fx = Fixture::new();
    let config = fx.write_config_with_hook();

    fx.apply(&config, &["--only", "hooks"]).success();

    assert!(!fx.path(".zshrc").exists(), "dotfile must not be linked");
    assert!(fx.path("hook_ran").exists(), "hook should run");
}

#[test]
fn test_apply_skip_hooks() {
    let fx = Fixture::new();
    let config = fx.write_config_with_hook();

    fx.apply(&config, &["--skip", "hooks"]).success();

    assert!(fx.path(".zshrc").is_symlink(), "dotfile should be linked");
    assert!(!fx.path("hook_ran").exists(), "hook must not run");
}

#[test]
fn test_apply_removes_orphaned_targets() {
    let fx = Fixture::new();

    let source_a = fx.path("file_a");
    let source_b = fx.path("file_b");
    fs::write(&source_a, "a\n").unwrap();
    fs::write(&source_b, "b\n").unwrap();

    let config_path = fx.path("config.toml");
    let both = format!(
        r#"
[[dotfiles]]
source = "{}"
target = "{}"

[[dotfiles]]
source = "{}"
target = "{}"
"#,
        source_a.display(),
        fx.path(".file_a").display(),
        source_b.display(),
        fx.path(".file_b").display()
    );
    fs::write(&config_path, both).unwrap();

    fx.apply(&config_path, &[]).success();
    assert!(fx.path(".file_a").is_symlink());
    assert!(fx.path(".file_b").is_symlink());

    // Drop file_b from the config; the old symlink must be cleaned up
    let only_a = format!(
        r#"
[[dotfiles]]
source = "{}"
target = "{}"
"#,
        source_a.display(),
        fx.path(".file_a").display()
    );
    fs::write(&config_path, only_a).unwrap();

    fx.apply(&config_path, &[])
        .success()
        .stdout(predicate::str::contains("removed from config"))
        .stdout(predicate::str::contains("Removed orphaned symlink"));

    assert!(fx.path(".file_a").is_symlink(), "kept dotfile stays linked");
    assert!(
        !fx.path(".file_b").exists() && !fx.path(".file_b").is_symlink(),
        "orphaned symlink should be removed"
    );

    let state = mimic::state::State::load(fx.path("state.toml")).unwrap();
    let targets: Vec<&str> = state.dotfiles.iter().map(|d| d.target.as_str()).collect();
    assert!(targets.iter().any(|t| t.ends_with(".file_a")));
    assert!(
        !targets.iter().any(|t| t.ends_with(".file_b")),
        "orphan should be untracked"
    );
}

#[test]
fn test_apply_leaves_non_mimic_orphan_in_place() {
    let fx = Fixture::new();

    let source = fx.path("file_a");
    fs::write(&source, "a\n").unwrap();

    let config_path = fx.path("config.toml");
    let config = format!(
        r#"
[[dotfiles]]
source = "{}"
target = "{}"
"#,
        source.display(),
        fx.path(".file_a").display()
    );
    fs::write(&config_path, config).unwrap();

    fx.apply(&config_path, &[]).success();

    // User replaces the symlink with a real file, then removes it from config
    fs::remove_file(fx.path(".file_a")).unwrap();
    fs::write(fx.path(".file_a"), "user content\n").unwrap();
    fs::write(&config_path, "").unwrap();

    fx.apply(&config_path, &[]).success();

    assert!(
        fx.path(".file_a").exists(),
        "user-owned file must not be deleted"
    );
    assert_eq!(
        fs::read_to_string(fx.path(".file_a")).unwrap(),
        "user content\n"
    );
}

#[test]
fn test_diff_shows_orphan_removals() {
    let fx = Fixture::new();

    let source = fx.path("file_a");
    fs::write(&source, "a\n").unwrap();

    let config_path = fx.path("config.toml");
    let config = format!(
        r#"
[[dotfiles]]
source = "{}"
target = "{}"
"#,
        source.display(),
        fx.path(".file_a").display()
    );
    fs::write(&config_path, config).unwrap();
    fx.apply(&config_path, &[]).success();

    fs::write(&config_path, "").unwrap();

    let mut cmd = assert_cmd::cargo_bin_cmd!("mimic");
    cmd.arg("diff")
        .arg("--config")
        .arg(&config_path)
        .arg("--state")
        .arg(fx.path("state.toml"));

    cmd.assert()
        .success()
        .stdout(predicate::str::contains("removed from config"));

    assert!(
        fx.path(".file_a").is_symlink(),
        "diff must not touch the filesystem"
    );
}

#[test]
fn apply_runs_remaining_sections_even_without_links_or_packages() {
    let fx = Fixture::new();
    let config = fx.path("config.toml");
    fs::write(
        &config,
        r#"
[mise.tools]
node = "22"

[[hooks]]
type = "command"
name = "check mise"
command = "test -f ~/.config/mise/config.toml && touch ~/ran"
on_failure = "fail"
"#,
    )
    .unwrap();

    fx.apply(&config, &["--dry-run"])
        .success()
        .stdout(predicate::str::contains("Write mise config"))
        .stdout(predicate::str::contains("Run activation hooks"));
    assert!(!fx.path(".config/mise/config.toml").exists());
    assert!(!fx.path("ran").exists());

    fx.apply(&config, &["--skip", "dotfiles,packages"])
        .success();
    assert!(fx.path("ran").exists());
}

#[test]
fn reapply_preserves_unchanged_templates_and_repairs_drift() {
    use std::time::SystemTime;

    let fx = Fixture::new();
    let config = fx.path("config.toml");
    fs::write(fx.path("source.hbs"), "{{host.name}}").unwrap();
    fs::write(
        &config,
        r#"
[[dotfiles]]
source = "source.hbs"
target = "~/first"

[[dotfiles]]
source = "source.hbs"
target = "~/second"
"#,
    )
    .unwrap();
    fx.executable("security", "#!/bin/sh\necho probe >> \"$HOME/probes\"\n");
    fx.apply(&config, &[]).success();
    let file = fx.path("first");
    let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    fs::File::open(&file).unwrap().set_modified(old).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let state = fx.path("state.toml");
    fs::File::open(&state).unwrap().set_modified(old).unwrap();
    fx.apply(&config, &[]).success();
    assert_eq!(state.metadata().unwrap().modified().unwrap(), old);
    assert_eq!(file.metadata().unwrap().modified().unwrap(), old);
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    #[cfg(target_os = "macos")]
    assert_eq!(
        fs::read_to_string(fx.path("probes"))
            .unwrap()
            .lines()
            .count(),
        2
    );

    fs::write(&file, "manual edit").unwrap();
    fx.apply(&config, &[])
        .success()
        .stdout(predicate::str::contains("drifted"));
    assert_eq!(fs::read_to_string(fx.path("second")).unwrap(), "default");
}

#[test]
fn package_preview_and_execution_share_one_inventory_per_kind() {
    let fx = Fixture::new();
    let config = fx.path("config.toml");
    fs::write(
        &config,
        r#"
[packages]
brew = ["git", "ripgrep", "bat", "git"]
cask = ["one", "two", "three"]
zb = ["jq", "fd"]

[[packages.homebrew]]
name = "ignored"
type = "cask"
only_roles = ["work"]
"#,
    )
    .unwrap();
    for manager in ["brew", "zb"] {
        fx.executable(
            manager,
            r#"#!/bin/sh
echo "${0##*/} $*" >> "$HOME/log"
case "$*" in
  "list --formula -1") echo git ;;
  "list --cask -1") echo two ;;
  "list") echo jq ;;
esac
"#,
        );
    }

    fx.apply(&config, &["--skip", "packages"]).success();
    assert!(!fx.path("log").exists());
    fx.apply(&config, &[])
        .success()
        .stdout(predicate::str::contains("ignored").not());
    let log = fs::read_to_string(fx.path("log")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            "brew list --formula -1",
            "brew list --cask -1",
            "zb list",
            "brew install ripgrep bat",
            "brew install --cask one",
            "brew install --cask three",
            "zb install fd",
        ]
    );
    let state = mimic::state::State::load(fx.path("state.toml")).unwrap();
    assert_eq!(state.packages.len(), 8);

    fs::write(fx.path("log"), "").unwrap();
    fx.command("doctor", &config).assert().success();
    let log = fs::read_to_string(fx.path("log")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            "brew list --formula -1",
            "brew list --cask -1",
            "zb list",
            "brew leaves",
        ]
    );
}

#[test]
fn partial_install_tracks_only_confirmed_packages() {
    let fx = Fixture::new();
    let config = fx.path("config.toml");
    fs::write(&config, "[packages]\nbrew = ['old', 'good', 'bad']\n").unwrap();
    fx.executable(
        "brew",
        r#"#!/bin/sh
case "$1" in
  list)
    echo old
    if test -f "$HOME/partial"; then echo good; fi
    ;;
  install)
    touch "$HOME/partial"
    echo "bad package" >&2
    exit 1
    ;;
esac
"#,
    );

    fx.apply(&config, &[])
        .failure()
        .stderr(predicate::str::contains("bad package"));
    let state = mimic::state::State::load(fx.path("state.toml")).unwrap();
    assert_eq!(
        state
            .packages
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["old", "good"]
    );
}

#[test]
fn unreadable_state_blocks_apply_before_any_mutation() {
    let fx = Fixture::new();
    let config = fx.write_config_with_hook();
    let path = fx.path("state.toml");
    fs::write(&path, "invalid[").unwrap();
    fx.apply(&config, &[])
        .failure()
        .stderr(predicate::str::contains("Failed to load state"));
    assert_eq!(fs::read_to_string(path).unwrap(), "invalid[");
    assert!(!fx.path(".zshrc").is_symlink());
    assert!(!fx.path("hook_ran").exists());
}

#[test]
fn existing_relative_link_is_adopted_and_recognized_by_status_and_cleanup() {
    let fx = Fixture::new();
    let config = fx.write_config_with_hook();
    std::os::unix::fs::symlink("zshrc", fx.path(".zshrc")).unwrap();

    fx.apply(&config, &["--only", "dotfiles"]).success();
    assert_eq!(
        fs::read_link(fx.path(".zshrc")).unwrap(),
        std::path::Path::new("zshrc")
    );
    let state = fx.path("state.toml");
    assert_cmd::cargo_bin_cmd!("mimic")
        .arg("status")
        .arg("--state")
        .arg(state)
        .assert()
        .success()
        .stdout(predicate::str::contains("1/1 dotfiles in sync"));
    fs::write(&config, "").unwrap();
    fx.apply(&config, &[]).success();
    assert!(!fx.path(".zshrc").is_symlink());
}
