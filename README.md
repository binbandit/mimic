# mimic

A declarative dotfile management system with symlink management, package installation, and drift detection.

## What is mimic?

mimic is a CLI tool for managing your development environment configuration. It creates symlinks for your dotfiles, installs packages via Homebrew or [zerobrew](https://github.com/lucasgelfond/zerobrew), and tracks everything in a state file. If anything drifts from the declared configuration (deleted symlinks, missing packages), mimic detects and fixes it.

**Key features:**
- **Declarative configuration** - Define your desired state in a TOML file
- **Safe operations** - Automatic backups, dry-run mode, interactive conflict resolution
- **State tracking** - Always knows what it manages, enabling safe undo operations
- **Drift detection** - Verify your system matches the declared configuration
- **Template variables** - Customize configs with user-defined and system variables
- **Secrets detection** - Scans files for API keys, tokens, and credentials (via ripsecrets)
- **Visual feedback** - Progress spinners show operation timing (auto-hidden in CI)
- **Better errors** - Full error chains with "To fix:" sections for actionable guidance
- **Multiple package managers** - Homebrew and zerobrew supported side-by-side

## Installation

```bash
git clone https://github.com/binbandit/mimic.git
cd mimic
cargo install --path .
```

## Daily use

Run these commands from a trusted dotfiles checkout or pass `--config ~/.dots/mimic.toml`.

| Command | What it does |
| --- | --- |
| `mimic diff` | Preview links, package installs, generated files and pending hooks. |
| `mimic apply` | Bring the local checkout into effect. A current machine needs no confirmation. |
| `mimic apply --only dotfiles` | Repair links and render templates without calling package managers or hooks. |
| `mimic sync` | Fast-forward a clean Git checkout, then apply that same manifest. |
| `mimic update` | Run only the maintenance and update hooks you configured. |
| `mimic run NAME` | Run one named command hook for the selected host. |
| `mimic adopt ~/.editorconfig` | Copy one file into the checkout, record it in the manifest and link it back. |
| `mimic doctor` | Check the host, files, packages and toolchains without running setup. |

**Migrating a rebuild script**

Move its Git pull to `mimic sync`. Put upgrades in `[maintenance]` and one-time
setup in `run = "once"` hooks. Use `run = "manual"` for a reset that you want
to trigger yourself. Existing command hooks default to `always`, so review
them before running `apply` or `sync`. Remove the old upgrade commands when
you enable their maintenance equivalents.

### A smaller manifest

Each mapping pairs the target on your machine with a source relative to the
manifest. These sections also work under a host, for example
`[hosts.laptop.links]`. Use `[[dotfiles]]` for per-entry role filters.

```toml
[links]
"~/.config/fish/functions" = "dotfiles/fish/functions"
"~/.config/fish/fish_plugins" = "dotfiles/fish/fish_plugins"

[templates]
"~/.gitconfig" = "templates/gitconfig.hbs"
"~/.config/mise/config.toml" = "templates/mise.toml.hbs"

[packages]
brew = ["fish", "mise", "ripgrep"]

[rust]
toolchains = ["stable"]
components = ["clippy", "rustfmt"]
targets = ["wasm32-unknown-unknown"]
default = "stable"

[[hooks]]
type = "mise"

[[hooks]]
type = "fisher"

[maintenance]
brew = true
mise = true
fisher = true
```

The Rust section expands to a `rustup` hook before the other hooks in its
section. The `mise` hook installs missing tools. Use either a mise dotfile or
`[mise.tools]` to own the global config. Mimic refuses to overwrite a symlink
or an unmanaged file with generated mise settings. The `fisher` hook assumes
Fisher is already available to Fish and compares `fish_plugins` with the
installed plugin list. The native `uv-python`, `cargo-install` and `pnpm-global`
hooks also check installed tools before scheduling work.

### Scheduling command hooks

```toml
[[hooks]]
type = "command"
name = "check-fish"
run = "on-change"
watch = ["dotfiles/fish/functions/check.fish"]
command = "fish -n ~/.config/fish/functions/check.fish"
on_failure = "fail"
```

| `run` | When Mimic runs the command |
| --- | --- |
| `always` | Every apply that includes hooks. This is the default. |
| `once` | Until the first success for this host and hook name. |
| `on-change` | First apply, then when the command, watched paths or file contents change. |
| `update` | Only during explicit maintenance or a named run. |
| `manual` | Only when invoked by name. |

Give hooks unique names. Watch source files that exist before apply.
Relative watch paths resolve next to the declaring manifest. Commands run
through `sh -c` in the directory where you invoked Mimic. Failed commands
are retried on the next eligible run. `on_failure = "fail"` stops execution
and returns an error. `on_failure = "continue"` reports a warning and moves on.
Use `mimic run NAME` to run a command again regardless of its saved completion.

## Converting Your Existing Dotfiles to mimic

This guide walks you through converting any existing dotfiles setup to work with mimic.

### Step 1: Understand Your Current Setup

First, identify where your dotfiles currently live:

```bash
# Find all your dotfiles
ls -la ~ | grep "^\."

# Common locations:
# - Scattered in home directory: ~/.vimrc, ~/.zshrc, etc.
# - In a dotfiles directory: ~/dotfiles/, ~/.dotfiles/
# - In version control: Already in a git repository
```

### Step 2: Organize Your Dotfiles Repository

Create or use an existing directory for your dotfiles:

```bash
# If starting fresh
mkdir -p ~/dotfiles
cd ~/dotfiles

# If you already have a git repo
cd ~/dotfiles  # or wherever your repo is
```

**Recommended structure:**
```
~/dotfiles/
├── mimic.toml           # Configuration file
├── dotfiles/            # Your actual dotfiles
│   ├── zshrc
│   ├── vimrc
│   ├── gitconfig
│   └── tmux.conf
└── README.md
```

### Step 3: Copy Your Dotfiles

Move your dotfiles from home directory into your repository:

```bash
cd ~/dotfiles

# Create the dotfiles directory
mkdir -p dotfiles

# Copy your dotfiles (keep originals for now)
cp ~/.zshrc dotfiles/zshrc
cp ~/.vimrc dotfiles/vimrc
cp ~/.gitconfig dotfiles/gitconfig
cp ~/.tmux.conf dotfiles/tmux.conf

# For directories (like .config subdirectories)
mkdir -p dotfiles/nvim
cp -r ~/.config/nvim/* dotfiles/nvim/
```

**Important:** Remove the leading dot from filenames in your repository. mimic will create the symlinks with the dot in your home directory.

### Step 4: Create mimic.toml

Create a `mimic.toml` file in your dotfiles repository:

```toml
# Personal variables (optional but useful)
[variables]
email = "your.email@example.com"
name = "Your Name"
editor = "vim"

# Dotfile entries - one for each file or directory
[[dotfiles]]
source = "dotfiles/zshrc"
target = "~/.zshrc"

[[dotfiles]]
source = "dotfiles/vimrc"
target = "~/.vimrc"

[[dotfiles]]
source = "dotfiles/gitconfig"
target = "~/.gitconfig"

[[dotfiles]]
source = "dotfiles/tmux.conf"
target = "~/.tmux.conf"

# For .config subdirectories
[[dotfiles]]
source = "dotfiles/nvim"
target = "~/.config/nvim"

# Packages you want installed
[packages]
brew = ["git", "neovim", "tmux"]
cask = ["visual-studio-code"]
zb = ["ripgrep", "jq"]
```

### Step 5: Preview the Changes

Before applying, see what mimic will do:

```bash
cd ~/dotfiles
mimic diff --config mimic.toml
```

This shows:
- Which symlinks will be created
- Which packages will be installed
- Any conflicts with existing files

### Step 6: Backup Your Originals

mimic will create backups automatically, but you can backup manually first:

```bash
# Backup all dotfiles you're about to replace
mkdir -p ~/dotfiles-backup
cp ~/.zshrc ~/dotfiles-backup/
cp ~/.vimrc ~/dotfiles-backup/
cp ~/.gitconfig ~/dotfiles-backup/
# ... etc
```

### Step 7: Test with Dry Run

See exactly what will happen without making changes:

```bash
mimic apply --dry-run --config ~/dotfiles/mimic.toml
```

### Step 8: Apply the Configuration

When ready, apply the configuration:

```bash
cd ~/dotfiles
mimic apply --config mimic.toml
```

mimic will:
1. Show you what changes will be made
2. Prompt for confirmation at each conflict
3. Automatically backup any existing files
4. Create symlinks from your home directory to the repository
5. Install missing packages

**Handling conflicts:**
- `[s]kip` - Keep existing file, don't create symlink
- `[o]verwrite` - Replace with symlink
- `[b]ackup` - Backup existing file, create symlink
- `[a]pply to all` - Use same choice for remaining conflicts

### Step 9: Verify Everything Works

Check that all symlinks are created correctly:

```bash
# Check symlink targets
ls -la ~/ | grep "\->"

# Example output:
# .zshrc -> /Users/you/dotfiles/dotfiles/zshrc
# .vimrc -> /Users/you/dotfiles/dotfiles/vimrc

# Verify status
mimic status
```

### Step 10: Commit to Git

If using git (recommended), commit your configuration:

```bash
cd ~/dotfiles
git init  # if not already a repo
git add .
git commit -m "Add mimic configuration"

# Push to GitHub (optional but recommended)
git remote add origin https://github.com/binbandit/dotfiles.git
git push -u origin main
```

## Common Migration Scenarios

### Scenario 1: Migrating from GNU Stow

If you're using GNU Stow with a structure like:
```
~/dotfiles/
├── vim/.vimrc
├── zsh/.zshrc
└── git/.gitconfig
```

Convert to mimic structure:
```bash
# Flatten the structure
mkdir -p ~/dotfiles/dotfiles
mv vim/.vimrc dotfiles/vimrc
mv zsh/.zshrc dotfiles/zshrc
mv git/.gitconfig dotfiles/gitconfig
```

Then create `mimic.toml` as shown in Step 4.

### Scenario 2: Migrating from Chezmoi

If you're using chezmoi with files like:
```
~/.local/share/chezmoi/
├── dot_vimrc
├── dot_zshrc
└── dot_gitconfig
```

Convert to mimic:
```bash
# Copy and rename files
mkdir -p ~/dotfiles/dotfiles
cp ~/.local/share/chezmoi/dot_vimrc ~/dotfiles/dotfiles/vimrc
cp ~/.local/share/chezmoi/dot_zshrc ~/dotfiles/dotfiles/zshrc
cp ~/.local/share/chezmoi/dot_gitconfig ~/dotfiles/dotfiles/gitconfig
```

For templated files in chezmoi, convert them to Handlebars syntax (mimic supports `.tmpl` and `.hbs` files with variable substitution).

### Scenario 3: Dotfiles Scattered in Home Directory

If your dotfiles are directly in `~` without a repository:

```bash
# Create repository
mkdir -p ~/dotfiles/dotfiles
cd ~/dotfiles

# Copy all dotfiles
cp ~/.zshrc dotfiles/zshrc
cp ~/.bashrc dotfiles/bashrc
cp ~/.vimrc dotfiles/vimrc
cp ~/.gitconfig dotfiles/gitconfig
cp ~/.tmux.conf dotfiles/tmux.conf

# Copy .config directories
mkdir -p dotfiles/config
cp -r ~/.config/nvim dotfiles/config/nvim
cp -r ~/.config/kitty dotfiles/config/kitty

# Create config file
cat > mimic.toml << 'EOF'
[variables]
email = "your@email.com"

[[dotfiles]]
source = "dotfiles/zshrc"
target = "~/.zshrc"

[[dotfiles]]
source = "dotfiles/vimrc"
target = "~/.vimrc"

# Add more as needed...
EOF

# Preview and apply
mimic diff
mimic apply
```

### Scenario 4: Machine-Specific Dotfiles

If you have different configurations for different machines (work vs. home):

```toml
# mimic.toml - base configuration
[variables]
email = "personal@email.com"

[[dotfiles]]
source = "dotfiles/zshrc"
target = "~/.zshrc"

# Host-specific configuration
[hosts.work]
variables = { email = "work@company.com" }

[[hosts.work.dotfiles]]
source = "dotfiles/work-gitconfig"
target = "~/.gitconfig"

[[hosts.work.packages.homebrew]]
name = "docker"
type = "cask"

[hosts.personal]
variables = { email = "personal@email.com" }

[[hosts.personal.dotfiles]]
source = "dotfiles/personal-gitconfig"
target = "~/.gitconfig"
```

Then apply with:
```bash
mimic apply --host work    # On work machine
mimic apply --host personal # On personal machine
```

## Troubleshooting Migration

### Problem: Symlinks Point to Wrong Location

**Symptom:** `ls -la ~/.zshrc` shows symlink to wrong path

**Fix:**
```bash
# Remove incorrect symlink
mimic undo

# Check your source paths in mimic.toml
# source paths are relative to the config file location
# If config is in ~/dotfiles/mimic.toml, then:
# source = "dotfiles/zshrc" means ~/dotfiles/dotfiles/zshrc

# Fix paths and reapply
mimic apply
```

### Problem: File Already Exists

**Symptom:** mimic says "Target already exists"

**Fix:**
- Choose `[b]ackup` to backup the existing file
- Or choose `[a]pply to all` then `backup all` to handle all conflicts at once
- Original files are saved as `.backup.{timestamp}`

### Problem: Package Installation Fails

**Symptom:** Homebrew package won't install

**Fix:**
```bash
# Check Homebrew is installed
brew --version

# If not installed:
/bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"

# Check package name is correct
brew search <package-name>

# Update package name in mimic.toml if needed
```

### Problem: zerobrew Package Installation Fails

**Symptom:** zerobrew package won't install / `zb` not found

**Fix:**
```bash
# Check zerobrew is installed
zb --version

# If not installed:
curl -fsSL https://zerobrew.rs/install | bash
# Then follow the export instruction it prints, or restart your terminal

# Check package name is correct (zerobrew uses Homebrew formula names)
brew search <package-name>
```

### Problem: Permission Denied

**Symptom:** Can't create symlink due to permissions

**Fix:**
```bash
# Check target directory permissions
ls -la ~/

# Ensure you own the directory
# For system directories, you may need to use different target paths

# Instead of system-wide directories, use user directories:
target = "~/.local/bin/something"  # Good
# Not: target = "/usr/local/bin/something"  # Requires sudo
```

## Tips for a Smooth Migration

1. **Start Small** - Begin with just 2-3 dotfiles, verify they work, then add more
2. **Keep Backups** - Don't delete your original files until you're confident everything works
3. **Test in Dry Run** - Always use `--dry-run` first when experimenting
4. **Use Git** - Keep your dotfiles in git so you can revert changes easily
5. **Document** - Add comments in mimic.toml to explain what each entry does
6. **One Machine First** - Test on one machine completely before syncing to others
7. **Check Symlinks** - Use `ls -la ~ | grep "\->"` to verify symlinks are correct

## Quick Start

### Single-Command Bootstrap

The fastest way to get started with an existing dotfiles repository:

```bash
mimic init --apply https://github.com/user/dotfiles
```

This command:
1. Clones the repository to `~/.config/mimic/repo/`
2. Automatically applies the configuration with auto-backup of conflicts
3. Installs declared packages
4. Shows progress with timing information

For branch trials, use:

```bash
mimic --branch trial init --apply https://github.com/user/dotfiles
```

This stores the clone at `~/.config/mimic/repos/trial/` and lets you run that config later with `mimic --branch trial apply`.

### Manual Setup

#### 1. Create a configuration file

Create `mimic.toml` in your dotfiles repository:

```toml
[variables]
email = "you@example.com"
name = "Your Name"
editor = "nvim"

[[dotfiles]]
source = "dotfiles/zshrc"
target = "~/.zshrc"

[[dotfiles]]
source = "dotfiles/gitconfig"
target = "~/.gitconfig"

[packages]
brew = ["git", "neovim"]
```

#### 1b. Compose config

You can extend your local config with additional repositories (including private repos):

```toml
[[extends]]
repo = "git@github.com:your-org/private-dotfiles.git"
branch = "main"

[[extends]]
repo = "https://github.com/your-org/team-dotfiles.git"
config = "profiles/work/mimic.toml"
```

How it works:
- Extended repos are cloned into `~/.config/mimic/extends/`
- Mimic refreshes the cache at most once per hour. Set `MIMIC_EXTENDS_TTL=0` to refresh on every online load.
- `diff`, `doctor`, `--dry-run` and `--offline` require cached copies. A first online `mimic hosts list` can populate them without applying anything.
- If a refresh fails, Mimic warns and uses the cached copy.
- Extended configs are merged first, then your local config overrides conflicts
- Cyclic `[[extends]]` chains are detected and reported with the full chain

Private repo authentication uses standard git auth:
- SSH URLs: your SSH agent/keychain handles auth
- HTTPS URLs: your git credential helper handles auth

#### 2. Preview changes

See what mimic would do without making changes:

```bash
mimic diff
```

#### 3. Apply configuration

Create symlinks and install packages:

```bash
mimic apply
```

Mimic will:
- Show you what changes will be made
- Prompt for confirmation (unless you use `--yes`)
- Create backups if files already exist at target locations
- Install missing packages
- Save state for drift detection and undo
- Display progress spinners with timing for each operation

#### 4. Verify everything is in sync

```bash
mimic status
```

#### 5. Edit dotfiles easily

Open the source file for any managed dotfile:

```bash
mimic edit ~/.zshrc
```

#### 6. Undo if needed

Remove symlinks and restore backups:

```bash
mimic undo
```

## Commands

### Global options

These options are available on all commands:

- `--config <PATH>` - Use a specific config file
- `--state <PATH>` - Use a specific state file
- `--host <NAME>` - Select host-specific config
- `--yes, -y` - Skip interactive confirmations
- `--dry-run, -n` - Preview changes without applying
- `--verbose, -v` - Show detailed output
- `--offline` - Skip the sync pull and require cached extended repos. Package managers and configured commands can still use the network.
- `--branch <NAME>` - Use the checkout and state created for a particular branch.

`--branch` takes precedence over `--config` and the current directory. Use
`mimic init <repo> --branch trial` first. A missing checkout is an error.
Branch state is separate, but targets still live in the same home directory.
Use `mimic undo --branch trial` to restore the previous links after a trial.

### `mimic apply`

Apply the configuration by creating symlinks and installing packages. Symlinks
created by a previous apply whose dotfile entry has since been removed from the
config are cleaned up automatically (backups are restored if one was taken).

```bash
mimic apply [OPTIONS]
```

**Options:**
- `--config <PATH>` - Path to config file (default: `./mimic.toml` or `~/.config/mimic/config.toml`)
- `--state <PATH>` - Path to the [state file](#state-file)
- `--only <SECTIONS>` - Apply only these sections: `dotfiles`, `packages`, `hooks`, `mise` (comma-separated or repeated)
- `--skip <SECTIONS>` - Apply everything except these sections
- `--replace` - Back up and replace previously managed links that you replaced locally. Review `diff` first. Even `--yes` leaves these replacements alone without this flag.
- `--yes, -y` - Skip confirmation prompts, auto-backup conflicts
- `--dry-run, -n` - Show what would happen without making changes
- `--verbose, -v` - Show detailed output

**Examples:**

```bash
mimic apply

mimic apply --dry-run

mimic apply --yes --config ~/dotfiles/mimic.toml

# Re-link dotfiles without touching packages or running hooks
mimic apply --only dotfiles

# Skip activation hooks
mimic apply --skip hooks

# Just run hooks (e.g. after fixing a tool manually)
mimic apply --only hooks

mimic apply --verbose
```

### `mimic sync`

`sync` requires a Git-tracked manifest and a clean checkout. It runs
`git pull --ff-only` before loading the new config. Git failure stops the
apply. A successful pull remains in the checkout even if you decline the
apply prompt. `sync --dry-run` and `sync --offline` skip the pull and use local
files. All `apply` section filters work with `sync`.

### `mimic update` and `mimic run`

Preview maintenance with `mimic update --dry-run`. Each switch under
`[maintenance]` defaults to false. `brew` runs update, upgrade and cleanup.
`mise` updates plugins and upgrades tools. `fisher` runs `fisher update`.
These commands can affect the whole installation. `update` also runs command
hooks marked `run = "update"`.

`mimic run NAME` executes exactly one matching command hook. `reset` is an
alias, so `mimic reset nvim` requires a command hook named `nvim`. Mimic
provides no built-in deletion or cache reset. Use `--dry-run` to preview
the selection.

### `mimic adopt`

```bash
mimic adopt ~/.editorconfig --dry-run
mimic adopt ~/.editorconfig --source dotfiles/editorconfig
```

Choose an unmanaged regular file under your home directory outside the
manifest directory. By default the repository path is `dotfiles/` followed
by the path relative to home. Mimic refuses existing destinations and
symlinks. It appends a `[[dotfiles]]` entry, backs up the file and links it.
Review the copy before committing, especially if the file contains private
settings. `adopt` leaves other links and hooks alone. `undo` restores managed
files but leaves your checkout and manifest edits in place.

### `mimic diff`

Preview changes without applying them. Shows what would be added or modified.

```bash
mimic diff [OPTIONS]
```

**Options:**
- `--config <PATH>` - Path to config file
- `--verbose, -v` - Show detailed output

**Output:**
- `+ dotfile` - New symlink would be created (green)
- `+ package` - Package would be installed (green)
- `~ dotfile` - Symlink would be modified (yellow)
- `- dotfile` - Symlink removed on next apply — entry left the config (red)
- `✓` - Already correct (gray)

Template dotfiles are also checked for content drift: the template is
re-rendered and compared against the live rendered file, so hand-edits to a
live config (or changed variables) show up as `~ dotfile ... (rendered content
drifted)`.

**Examples:**

```bash
mimic diff

mimic diff --config machines/work.toml
```

### `mimic status`

Check if the system matches the last applied configuration. Detects drift like missing symlinks or uninstalled packages.

```bash
mimic status [OPTIONS]
```

**Options:**
- `--state <PATH>` - Path to state file
- `--verbose, -v` - Show all resources individually

**Exit codes:**
- `0` - All resources in sync
- `1` - Drift detected
- `2` - Error

**Examples:**

```bash
mimic status

mimic status --verbose
```

### `mimic doctor`

Read-only health check for the whole setup. Never modifies anything.

```bash
mimic doctor [OPTIONS]
```

**Checks:**
- Config parses (including cached `extends` repos)
- Toolchain setup and generated mise settings are current
- The detected hostname matches a `[hosts.*]` entry (or warns loudly)
- Symlinks are intact: broken links, targets replaced by real files, links
  pointing at the wrong source
- Rendered template output matches a fresh render (catches hand-edited live
  files and changed templates/variables)
- Orphaned entries: state entries whose dotfile left the config, and stale
  files in `~/.mimic/rendered/`
- Packages: declared-but-missing, plus a count of installed-but-undeclared
  (see `mimic clean --dry-run` for the full list)

**Exit codes:**
- `0` - No problems (warnings may still be printed)
- `1` - Problems found

**Examples:**

```bash
mimic doctor

# Health-check as a specific host, without network access
mimic doctor --host work-laptop --offline
```

### `mimic undo`

Undo the last apply operation by removing symlinks and restoring backups.

```bash
mimic undo [OPTIONS]
```

**Options:**
- `--state <PATH>` - Path to state file
- `--verbose, -v` - Show detailed output

**Examples:**

```bash
mimic undo

mimic undo --verbose
```

### `mimic init`

Bootstrap a dotfiles checkout under the [configuration root](#configuration-file-discovery).

```bash
mimic init <REPO> [OPTIONS]
```

**Arguments:**
- `<REPO>` - Repository URL (HTTPS or SSH)

**Options:**
- `--apply` - Automatically apply configuration after cloning (uses `--yes`)

**Examples:**

```bash
# Clone repository only
mimic init https://github.com/user/dotfiles

# Clone and immediately apply
mimic init --apply https://github.com/user/dotfiles

# Clone and apply an isolated branch trial
mimic --branch trial init --apply https://github.com/user/dotfiles

# With SSH URL
mimic init --apply git@github.com:user/dotfiles.git
```

**Behavior:**
- Clones with `--depth 1` for faster downloads
- Stores the repository in `<root>/repo/` or `<root>/repos/<branch>/` when `--branch` is set
- When using `--apply`, automatically runs `mimic apply --yes` with the cloned config
- Shows progress with timing information

**Error handling:**
- Checks if repository directory already exists
- Validates git is installed
- Provides actionable error messages for common issues (auth failures, network errors)

### `mimic edit`

Open the source file for a dotfile target in your editor.

```bash
mimic edit <TARGET>
```

**Arguments:**
- `<TARGET>` - Target path of the dotfile (e.g., `~/.zshrc`)

**Options:**
- `--config <PATH>` - Path to config file (if state file doesn't exist)
- `--verbose, -v` - Show source path and editor name

**Examples:**

```bash
# Edit zshrc source file
mimic edit ~/.zshrc

# Works with both tilde and absolute paths
mimic edit ~/.gitconfig
mimic edit /Users/username/.vimrc

# With verbose output
mimic edit ~/.zshrc --verbose
```

**Behavior:**
- First checks state file (`~/.config/mimic/state.toml`) for source path
- Falls back to config file if state doesn't exist
- Opens file in `$EDITOR`, or falls back to `vim`, then `nano`
- Resolves relative source paths relative to config file location

**Error handling:**
- Provides clear error if target not found in state or config
- Guides user to set `$EDITOR` if no editor available
- Shows actionable steps for common issues

### `mimic hosts`

List and inspect multi-machine configurations.

```bash
mimic hosts <COMMAND>
```

**Subcommands:**
- `list` - List all configured hosts with their effective (inherited) roles, aliases, and inheritance
- `show <HOST>` - Show merged (effective) configuration for a specific host
- `show <HOST> --diff` - Show only what the host overrides or adds vs the defaults
- `show <HOST> --raw` - Show the host's own section without merging defaults

**Examples:**

```bash
# List all available hosts (roles include inherited ones)
mimic hosts list

# Show the effective config a specific host would use
mimic hosts show work-laptop

# Review a host: only its overrides, not the whole merged config
mimic hosts show work-laptop --diff

# Inspect the unmerged section as written in the config
mimic hosts show work-laptop --raw
```

**Behavior:**
- Lists all hosts defined in `[hosts.*]` sections
- Shows merged config after inheritance resolution; variables print sorted
- `show` accepts aliases and short names, same as hostname detection
- Useful for debugging multi-machine setups

### `mimic render`

Preview template rendering without applying changes.

```bash
mimic render <TEMPLATE> [OPTIONS]
```

**Arguments:**
- `<TEMPLATE>` - Path to template file (`.tmpl` or `.hbs`)

**Options:**
- `--config <PATH>` - Path to config file (for variables)
- `--host <HOST>` - Render with host-specific variables (any configured host, not just this machine)

**Examples:**

```bash
# Preview template output
mimic render dotfiles/config.fish.tmpl

# Preview what another machine will get, from any machine
mimic render dotfiles/gitconfig.tmpl --host work-laptop

# Check what variables are available
mimic render templates/zshrc.tmpl --verbose
```

**Behavior:**
- Renders Handlebars template with current variables
- Shows output to stdout (doesn't write files)
- Useful for debugging template syntax and variables

### `mimic secrets`

Manage secrets stored in macOS Keychain.

```bash
mimic secrets <COMMAND>
```

**Subcommands:**
- `set <KEY>` - Store a secret (prompts for value)
- `get <KEY>` - Retrieve a secret value
- `list` - List all stored secrets
- `rm <KEY>` - Remove a secret
- `export` - Export secrets as shell environment variables

**Examples:**

```bash
# Store a secret (will prompt for value)
mimic secrets set github_token

# Retrieve a secret
mimic secrets get github_token

# List all secrets
mimic secrets list

# Export as environment variables
eval $(mimic secrets export)

# Remove a secret
mimic secrets rm old_api_key
```

**Behavior:**
- Stores secrets in macOS Keychain (secure, encrypted)
- Secrets can be referenced in config as `{{ secrets.KEY }}`
- Export format: `export KEY="value"`
- Only works on macOS (requires Keychain access)

## Configuration Reference

### File structure

```toml
[variables]
key = "value"

[[dotfiles]]
source = "path/to/source"
target = "path/to/target"

# Simple format (recommended)
[packages]
brew = ["git", "neovim", "ripgrep"]  # Homebrew formulae
cask = ["visual-studio-code", "docker"]  # Homebrew casks
zb = ["jq", "wget"]  # zerobrew packages

# Or use verbose format for role filtering
[[packages.homebrew]]
name = "package-name"
type = "formula"  # or "cask"
only_roles = ["work"]  # optional: only install on hosts with these roles
skip_roles = ["server"]  # optional: skip on hosts with these roles

[[packages.zerobrew]]
name = "ripgrep"
type = "formula"
only_roles = ["work"]
```

**Strict parsing:** unknown or misspelled keys anywhere in the config are a
hard error, not a silent no-op. A typo like `tempalte = true` or an
unsupported section fails immediately at load time instead of quietly doing
nothing on the next machine you set up.

### Variables section

Define custom variables that can be used in templates (future feature) and help document your configuration.

```toml
[variables]
email = "user@example.com"
name = "User Name"
editor = "nvim"
shell = "zsh"
```

**System variables** (automatically available):
- `{{ hostname }}` - System hostname
- `{{ username }}` - Current username
- `{{ os }}` - Operating system (e.g., "macos", "linux")
- `{{ arch }}` - CPU architecture (e.g., "aarch64", "x86_64")

### Dotfiles

Each dotfile entry creates a symlink from target to source.

```toml
[[dotfiles]]
source = "dotfiles/zshrc"    # Path to source file (relative to config or absolute)
target = "~/.zshrc"          # Where to create symlink (~ expands to home dir)
```

**Path expansion:**
- `~` expands to home directory
- Environment variables like `$HOME` are expanded
- Relative paths in `source` are relative to the config file location

### Packages

Packages are installed via Homebrew or [zerobrew](https://github.com/lucasgelfond/zerobrew) (a 5–20× faster experimental Homebrew alternative).

**Simple format (recommended):**

```toml
[packages]
brew = ["git", "neovim", "tmux", "ripgrep"]
cask = ["visual-studio-code", "docker"]

# zerobrew packages (same syntax, uses `zb install` instead of `brew install`)
zb = ["jq", "wget", "sqlite"]
```

**Verbose format (for role filtering):**

```toml
[[packages.homebrew]]
name = "git"
type = "formula"  # "formula" for CLI tools, "cask" for GUI apps
only_roles = ["work"]  # optional: only install on hosts with these roles
skip_roles = ["server"]  # optional: skip on hosts with these roles

[[packages.zerobrew]]
name = "ripgrep"
type = "formula"
only_roles = ["work"]
```

**Package behavior:**
- mimic installs declared packages if missing
- mimic **never** uninstalls packages during `apply` (safe by design); use `mimic clean` to remove packages not in config
- Homebrew and zerobrew packages are tracked independently in state

**zerobrew vs Homebrew:**
- zerobrew (`zb`) is a performance-optimized client for the Homebrew ecosystem — 5–20× faster installs via content-addressable storage and APFS clonefiles
- It is experimental; use it alongside Homebrew for packages where speed matters
- If `zb` is not installed, mimic will error clearly and point you to `https://zerobrew.rs`

### Hosts

Per-machine overrides live under `[hosts.<name>]`. Every field from the top
level (variables, dotfiles, packages, hooks, secrets, mise) can be overridden
or extended per host.

```toml
[hosts.base-mac]
roles = ["mac"]
[hosts.base-mac.variables]
shell = "fish"

[hosts.work-laptop]
inherits = "base-mac"           # merge chain: defaults → base-mac → work-laptop
aliases = ["wl", "work-laptop.corp.example.com"]
roles = ["work"]                # effective roles: mac + work
[hosts.work-laptop.variables]
email = "me@company.com"
```

**Inheritance (`inherits`):** hosts can inherit from another host. The chain is
merged ancestor-first, so children override parents, and parents override the
global defaults. Roles accumulate across the chain. Cycles and unknown parents
are load-time errors.

**Hostname matching:** the current machine's hostname is matched against host
entries in tiers — first exact key/alias match, then case-insensitive, then by
first label (so a `[hosts.elara]` entry matches `elara.local` and
`elara.localdomain`, and vice versa). If several entries match the same name,
mimic errors and asks for `--host`. If *nothing* matches, mimic prints a loud
warning and applies only the defaults:

```
Warning: no [hosts] entry matches 'elara.localdomain' — applying defaults only.
```

Use `mimic doctor` to verify which host entry your machine resolves to.

## Configuration File Discovery

The configuration root below is `~/Library/Application Support/mimic` on
macOS and `$XDG_CONFIG_HOME/mimic` on Linux (normally `~/.config/mimic`).

1. A selected branch uses only `<root>/repos/<branch>/mimic.toml`.
2. Otherwise an explicit `--config` selects the manifest.
3. Mimic tries `./mimic.toml`, then `~/mimic.toml`.
4. It checks `mimic.toml`, `config.toml` and `repo/mimic.toml` under the configuration root.
5. It checks `~/.dots/mimic.toml`, then `~/.dotfiles/mimic.toml`.

## State File

Mimic stores state in `<root>/state.toml` or
`<root>/states/<branch>/state.toml`. An explicit `--state` overrides either
path. Use separate state files for independent manifests that manage
different sets of targets. Removing an entry from a manifest can cause
Mimic to remove its tracked link on the next apply.

State records the active host, dotfile paths, backups, installed packages
and successful `once` or `on-change` completions. It stores a fingerprint
instead of the command or watched file contents. A malformed state file
stops the operation so the existing undo history survives.

## Conflict Resolution

When applying configuration, mimic may find existing files at target locations.

**Interactive mode** (default):
- Shows each conflict
- Prompts: [s]kip, [o]verwrite, [b]ackup, [a]pply to all
- Backup creates `{filename}.backup.{timestamp}`

**Automatic mode** (`--yes` flag):
- Backs up conflicting files on first application
- Leaves local replacements of tracked links alone unless you pass `--replace`

## Visual Feedback

### Progress Spinners

mimic shows progress spinners during long-running operations:

- **Cloning repositories** - `mimic init` shows timing for git clone
- **Creating symlinks** - Each dotfile operation displays progress
- **Installing packages** - Homebrew installations show timing
- **CI/non-TTY detection** - Spinners automatically hidden in CI environments

**Example output:**
```
⠋ Cloning repository from https://github.com/user/dotfiles...
✓ Repository cloned to ~/.config/mimic/repo (took 2.34s)

⠋ Linking ~/.zshrc...
✓ Linked ~/.zshrc (took 0.08s)

⠋ Installing neovim...
✓ Installed neovim (took 8.12s)
```

Spinners detect CI environments via the `CI` environment variable and automatically disable themselves for clean log output.

## Error Handling

mimic provides detailed error messages with full error chains and actionable guidance.

**Error message structure:**
- **Main error** - What went wrong
- **Caused by chain** - Technical details and root cause
- **To fix section** - Actionable steps with commands

**Example:**
```
Error: Failed to read config file: /path/to/mimic.toml

Caused by:
  → No such file or directory (os error 2)

To fix:
  - Check that the file exists
  - Verify you have read permissions
  - Ensure the path is correct
```

**BrokenPipe handling:** When piping output to commands like `head` or closing a pager, mimic exits cleanly without showing errors.

**Partial failures**

Apply saves completed work before returning a required failure. A failed
package batch stops dependent hooks and records packages confirmed installed.
Missing dotfile sources retain the existing warning behavior.

## Examples

See the `examples/` directory for complete working examples:

- **`examples/basic/`** - Simple configuration with common dotfiles and packages
- **`examples/advanced/`** - Organized structure with machine-specific configs

Run an example:

```bash
cd examples/basic
mimic apply --config mimic.toml
```

## Design Philosophy

mimic follows these principles:

1. **Declarative** - State what you want, not how to get there
2. **Safe by default** - Backups, dry-run, confirmations
3. **Additive only** - Install declared packages, never auto-uninstall
4. **Transparent** - State file shows exactly what's managed
5. **Recoverable** - Undo restores previous state

## License

MIT

## Contributing

Contributions welcome! Please open an issue or pull request.
