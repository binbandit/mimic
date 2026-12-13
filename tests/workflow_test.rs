use assert_cmd::Command;
use mimic::state::State;
use predicates::str::contains;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use tempfile::TempDir;

struct Home(TempDir);

impl Home {
    fn new(config: &str) -> Self {
        let home = Self(TempDir::new().unwrap());
        home.write("mimic.toml", config);
        home
    }

    fn path(&self, file: &str) -> PathBuf {
        self.0.path().join(file)
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.path(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn executable(&self, name: &str, script: &str) {
        self.write(name, &format!("#!/bin/sh\n{script}\n"));
        fs::set_permissions(self.path(name), fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn mimic(&self, command: &str) -> Command {
        let mut cmd = assert_cmd::cargo_bin_cmd!("mimic");
        cmd.current_dir(self.0.path())
            .env("HOME", self.0.path())
            .env("XDG_CONFIG_HOME", self.path(".config"))
            .env("CARGO_HOME", self.path(".cargo"))
            .env("PATH", format!("{}:/usr/bin:/bin", self.0.path().display()))
            .arg(command)
            .arg("--yes");
        cmd
    }
}

#[test]
fn required_failure_is_not_success_and_completed_links_survive() {
    let h = Home::new(
        r#"
[[dotfiles]]
source = "source"
target = "~/link"
[[hooks]]
type = "command"
name = "required"
command = "exit 7"
on_failure = "fail"
"#,
    );
    h.write("source", "example");
    h.mimic("apply")
        .args(["--state", "state.toml"])
        .assert()
        .failure()
        .stderr(contains("required"));
    assert_eq!(State::load(h.path("state.toml")).unwrap().dotfiles.len(), 1);
}

#[test]
fn branch_selects_its_only_config_and_its_own_state() {
    let h = Home::new("[[dotfiles]]\nsource='default'\ntarget='~/base'\n");
    h.write("default", "default");
    h.mimic("apply").assert().success();
    h.mimic("apply")
        .args(["--branch", "trial"])
        .assert()
        .failure();
    let root = if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else {
        ".config"
    };
    let repo = format!("{root}/mimic/repos/trial");
    h.write(
        &format!("{repo}/mimic.toml"),
        "[[dotfiles]]\nsource='trial'\ntarget='~/trial'\n",
    );
    h.write(&format!("{repo}/trial"), "trial");
    h.mimic("apply")
        .args(["--branch", "trial", "--config", "mimic.toml"])
        .assert()
        .success();
    assert!(h.path("base").is_symlink() && h.path("trial").is_symlink());
    h.mimic("undo")
        .args(["--branch", "trial"])
        .assert()
        .success();
    assert!(h.path("base").is_symlink() && !h.path("trial").is_symlink());
    h.mimic("apply")
        .args(["--branch", "../repo"])
        .assert()
        .failure();
}

#[test]
fn replaced_managed_files_need_explicit_replacement() {
    let h = Home::new("[[dotfiles]]\nsource='source'\ntarget='~/link'\n");
    h.write("source", "managed");
    h.mimic("apply").assert().success();
    fs::remove_file(h.path("link")).unwrap();
    h.write("link", "mine");
    h.mimic("apply")
        .assert()
        .failure()
        .stderr(contains("--replace"));
    assert_eq!(fs::read_to_string(h.path("link")).unwrap(), "mine");
    h.mimic("apply").arg("--replace").assert().success();
    h.mimic("undo").assert().success();
    assert_eq!(fs::read_to_string(h.path("link")).unwrap(), "mine");
}

#[test]
fn hooks_are_planned_per_host_and_only_successes_are_remembered() {
    let h = Home::new(
        r#"
[hosts.laptop]
roles = ["dev"]
[hosts.other]
roles = ["dev"]
[[hooks]]
type = "command"
name = "first"
command = "echo first >> log"
run = "once"
on_failure = "fail"
[[hooks]]
type = "command"
name = "compile"
command = "echo compile >> log && test -e ready"
run = "on-change"
watch = ["input"]
on_failure = "fail"
[[hooks]]
type = "command"
name = "admin"
command = "exit 1"
only_roles = ["admin"]
on_failure = "fail"
"#,
    );
    h.write("input", "input");
    h.mimic("diff")
        .args(["--host", "laptop"])
        .assert()
        .success()
        .stdout(contains("compile"));
    h.mimic("apply")
        .args(["--host", "laptop", "-n"])
        .assert()
        .success();
    assert!(!h.path("log").exists());
    h.mimic("apply")
        .args(["--host", "laptop"])
        .assert()
        .failure();
    h.write("ready", "");
    for _ in 0..2 {
        h.mimic("apply")
            .args(["--host", "laptop"])
            .assert()
            .success();
    }
    h.write("input", "changed");
    h.mimic("apply")
        .args(["--host", "laptop"])
        .assert()
        .success();
    h.mimic("apply")
        .args(["--host", "other"])
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(h.path("log")).unwrap(),
        "first\ncompile\ncompile\ncompile\nfirst\ncompile\n"
    );
}

#[test]
fn maintenance_and_manual_actions_are_explicit() {
    let h = Home::new(
        r#"
[maintenance]
brew = true
[[hooks]]
type = "command"
name = "refresh"
command = "echo refresh >> log"
run = "update"
on_failure = "fail"
[[hooks]]
type = "command"
name = "nvim"
command = "echo reset >> log"
run = "manual"
on_failure = "fail"
"#,
    );
    h.executable("brew", "echo \"$*\" >> log");
    h.mimic("apply").assert().success();
    h.mimic("update")
        .arg("-n")
        .assert()
        .success()
        .stdout(contains("refresh"));
    h.mimic("run").args(["nvim", "-n"]).assert().success();
    assert!(!h.path("log").exists());
    h.mimic("update").assert().success();
    let log = fs::read_to_string(h.path("log")).unwrap();
    assert!(log.contains("brew") || log.contains("upgrade"));
    assert!(log.contains("refresh") && !log.contains("reset"));
    h.mimic("run").arg("nvim").assert().success();
    h.mimic("run").arg("nope").assert().failure();
    assert!(
        fs::read_to_string(h.path("log"))
            .unwrap()
            .ends_with("reset\n")
    );
}

#[test]
fn adopt_is_scoped_to_one_file_and_undo_restores_it() {
    let h = Home::new("");
    let original =
        "[[hooks]]\ntype='command'\nname='unrelated'\ncommand='touch ran'\non_failure='fail'\n";
    h.write("repo/mimic.toml", original);
    h.write(".config/editor/settings", "personal\n");
    let adopt = || {
        let mut c = h.mimic("adopt");
        c.args(["--config", "repo/mimic.toml", "~/.config/editor/settings"]);
        c
    };
    adopt().arg("-n").assert().success();
    adopt().args(["--source", "../outside"]).assert().failure();
    assert_eq!(
        fs::read_to_string(h.path("repo/mimic.toml")).unwrap(),
        original
    );
    let source = h.path("repo/dotfiles/.config/editor/settings");
    let target = h.path(".config/editor/settings");
    assert!(!source.exists() && !target.is_symlink());
    adopt().assert().success();
    assert_eq!(
        fs::canonicalize(&target).unwrap(),
        source.canonicalize().unwrap()
    );
    assert_eq!(fs::read_to_string(&source).unwrap(), "personal\n");
    h.mimic("diff")
        .args(["--config", "repo/mimic.toml"])
        .assert()
        .success()
        .stdout(contains("settings"));
    assert!(!h.path("ran").exists());
    h.mimic("undo").assert().success();
    assert!(!target.is_symlink());
    assert_eq!(fs::read_to_string(&target).unwrap(), "personal\n");
}

#[test]
fn sync_pulls_before_planning_and_refuses_a_dirty_checkout() {
    let h = Home::new("");
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(h.0.path())
            .env("HOME", h.0.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "remote"]);
    let commit = || {
        git(&["-C", "remote", "add", "."]);
        git(&[
            "-C",
            "remote",
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "fixture",
        ]);
    };
    h.write("remote/mimic.toml", "");
    commit();
    git(&["clone", "remote", "local"]);
    h.write("remote/mimic.toml", "[links]\n'~/link' = 'source'\n");
    h.write("remote/source", "updated");
    commit();
    let sync = || {
        let mut c = h.mimic("sync");
        c.args(["-c", "local/mimic.toml"])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        c
    };
    sync().arg("-n").assert().success();
    assert!(!h.path("local/source").exists() && !h.path("link").exists());
    sync().assert().success();
    assert_eq!(fs::read_to_string(h.path("link")).unwrap(), "updated");
    h.write("local/source", "mine");
    sync().assert().failure().stderr(contains("Local changes"));
    assert_eq!(fs::read_to_string(h.path("link")).unwrap(), "mine");
}

#[test]
fn native_hooks_only_install_missing_tools() {
    let h = Home::new(
        r#"
[rust]
toolchains = ["stable"]
components = ["rustfmt", "clippy"]
targets = ["wasm32-unknown-unknown"]
default = "stable"
[[hooks]]
type = "mise"
[[hooks]]
type = "uv-python"
version = "3.13"
symlinks = { python = "~/python" }
[[hooks]]
type = "fisher"
[[hooks]]
type = "cargo-install"
packages = [{ name = "editor", git = "https://example.org/editor" }]
[[hooks]]
type = "pnpm-global"
packages = ["tsc"]
"#,
    );
    h.write("python3", "");
    std::os::unix::fs::symlink(h.path("python3"), h.path("python")).unwrap();
    h.write(".config/fish/fish_plugins", "foo/bar\n");
    h.executable("rustup", r#"case "$1 $2" in
'toolchain list') echo 'stable-aarch64-apple-darwin (active, default)' ;;
'component list') echo rustfmt-aarch64-apple-darwin; if test -f installed; then echo clippy-aarch64-apple-darwin; fi ;;
'target list') echo wasm32-unknown-unknown ;;
*) echo "$*" >> mutations; touch installed ;;
esac"#);
    for (name, arg, output) in [
        ("uv", "python find", r#"echo "$HOME/python3""#),
        (
            "cargo",
            "install --list",
            "echo 'editor v1.0:'; echo '    editor'",
        ),
        ("pnpm", "list -g", r#"echo '[{"dependencies":{"tsc":{}}}]'"#),
        ("fish", "--no-config -c", "echo foo/bar"),
        ("mise", "ls --global", "echo '{}'"),
    ] {
        h.executable(name, &format!(r#"if test "$1 $2" = '{arg}'; then {output}; else echo "$*" >> "$HOME/mutations"; fi"#));
    }
    h.mimic("diff")
        .assert()
        .success()
        .stdout(contains("clippy"));
    h.mimic("doctor")
        .assert()
        .success()
        .stdout(contains("clippy"));
    assert!(!h.path("mutations").exists());
    h.mimic("apply").assert().success();
    h.mimic("apply").assert().success();
    assert_eq!(
        fs::read_to_string(h.path("mutations")).unwrap(),
        "component add --toolchain stable clippy\n"
    );
}

#[test]
fn branches_can_temporarily_take_over_the_same_link() {
    let h = Home::new("[links]\n'~/shared'='default'\n");
    h.write("default", "default");
    h.mimic("apply").assert().success();
    h.mimic("undo").arg("-n").assert().success();
    let original = fs::read_link(h.path("shared")).unwrap();
    h.write("trial/mimic.toml", "[links]\n'~/shared'='trial'\n");
    h.write("trial/trial", "trial");
    h.mimic("apply")
        .args(["--config", "trial/mimic.toml", "--state", "trial.toml"])
        .assert()
        .success();
    h.mimic("undo")
        .args(["--state", "trial.toml"])
        .assert()
        .success();
    assert_eq!(fs::read_link(h.path("shared")).unwrap(), original);
}

#[test]
fn generated_mise_config_respects_existing_links() {
    let h = Home::new("[mise.tools]\nnode='22'\n");
    h.write("source", "original");
    fs::create_dir_all(h.path(".config/mise")).unwrap();
    let link = h.path(".config/mise/config.toml");
    std::os::unix::fs::symlink(h.path("source"), &link).unwrap();
    h.mimic("apply").args(["--only", "mise"]).assert().failure();
    assert!(link.is_symlink());
    assert_eq!(fs::read_to_string(&link).unwrap(), "original");
}

#[test]
fn changing_link_source_preserves_the_pre_mimic_backup() {
    let h = Home::new("");
    h.write("target", "original");
    for source in ["a", "b"] {
        h.write("mimic.toml", &format!("[links]\n'~/target'='{source}'\n"));
        h.write(source, source);
        h.mimic("apply").assert().success();
        assert_eq!(fs::read_to_string(h.path("target")).unwrap(), source);
    }
    h.mimic("undo").assert().success();
    assert!(!h.path("target").is_symlink());
    assert_eq!(fs::read_to_string(h.path("target")).unwrap(), "original");
}

#[test]
fn current_host_needs_no_prompt_and_checks_template_permissions() {
    let h = Home::new(
        "[hosts.home.links]\n'~/link'='source'\n[hosts.home.templates]\n'~/rendered'='input'\n",
    );
    h.executable("security", "exit 0");
    h.write("source", "example");
    h.write("input", "{{host.name}}");
    h.mimic("apply").args(["-H", "home"]).assert().success();
    assert_eq!(fs::read_to_string(h.path("rendered")).unwrap(), "home");
    let mut cmd = assert_cmd::cargo_bin_cmd!("mimic");
    cmd.current_dir(h.0.path())
        .env("HOME", h.0.path())
        .env("XDG_CONFIG_HOME", h.path(".config"))
        .env("PATH", h.0.path())
        .args(["apply", "-H", "home"])
        .assert()
        .success()
        .stdout(contains("in sync"));
    let rendered = fs::read_link(h.path("rendered")).unwrap();
    fs::set_permissions(
        rendered.parent().unwrap(),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    h.mimic("apply").args(["-H", "home"]).assert().success();
    assert_eq!(
        rendered
            .parent()
            .unwrap()
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
}
