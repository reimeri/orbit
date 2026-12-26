![Radar coding agent with a staged session open](assets/marketing/radar-banner.png)

Radar is a coding agent harness made for OpenAI models. It was created because the
codex CLI is limited by the terminal and the ChatGPT desktop app is slow garbage.

## Features

- Native rust executable (uses [iced](https://github.com/iced-rs/iced) under the hood)
  - Extremely fast
  - Light on system resources
- Very light base system instructions (~100 tokens)
- Code mode with essential tools
  - [Shell and file editing](docs/code-mode.md)
  - [Async questionnaires](docs/questionnaires.md)
  - Image viewing and generation
  - [Sound generation and playback](docs/images.md#sound-generation)
  - Web search
  - [Integrated browser](docs/browser.md)
  - [Subagents](docs/subagents.md)
- [File tags](docs/file-tags.md) and [pasted or dropped attachments](docs/images.md#attach-files-to-chat)
- Voice dictation in chat, [questionnaire answers](docs/questionnaires.md#dictation)
  and [project notes](docs/images.md#dictate-project-notes). Record for up to five
  minutes, even through dialogs or while using another app. Press Stop to transcribe.
- Spell checking
- Markdown and LaTeX rendering, with syntax highlighting for language-tagged code blocks
- [File previews](docs/file-previews.md) for audio, PDF, text/code, Markdown, images, SVG, and CSV
- Image rendering from local and remote files
- Git worktrees for parallel sessions
- Skill support
- Durable sessions which allow resuming even after a crash
- Generally supports all the features of Codex

## Install

Radar requires x86_64 Linux and a Wayland desktop.
Upgrading from Orbit? [Move your settings and sessions](#migrating-from-orbit)
before launching Radar for the first time.

### AppImage

Download the `.AppImage` from [GitHub Releases](https://github.com/reimeri/radar/releases).
In the download directory, run following to launch the app:

```sh
chmod +x Radar-*-x86_64.AppImage
./Radar-*-x86_64.AppImage
```

For audio, install FFmpeg (`ffprobe`, `ffmpeg`) and coreutils (`timeout`).
For playback and dictation, install PipeWire tools (`pw-play`, `pw-record`).
For PDF previews, the AppImage uses the system’s Poppler utilities
(`poppler-utils` on Debian/Ubuntu/Fedora, `poppler` on Arch).

### Nix

With [Nix](https://nixos.org/download/) installed, run this command to install
Radar from GitHub into your user profile (no clone needed):

```sh
nix --extra-experimental-features 'nix-command flakes' profile add github:reimeri/radar
```

Launch **Radar** from the desktop menu or run `radar` in a terminal.

<details>
<summary>Declaratively in the NixOS configuration</summary>

For a declarative NixOS install, add Radar as an input and package in your system flake (replace `hostname` with your configuration name):

```nix
{
  inputs.radar = {
     url = "github:reimeri/radar";
     inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = { nixpkgs, radar, ... }: {
    nixosConfigurations.hostname = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        ./configuration.nix
        ({ pkgs, ... }: {
          environment.systemPackages = [
            radar.packages.${pkgs.system}.default
          ];
        })
      ];
    };
  };
}
```

</details>

## Directories & Configuration

Radar stores state under `$XDG_CONFIG_HOME/radar` (default `~/.config/radar`):

| Path                              | Contents                                                                                   |
| --------------------------------- | ------------------------------------------------------------------------------------------ |
| `settings.json`                   | Projects, favorites, layout and defaults                                                   |
| `browser/`                        | CEF state and per-project browser profiles (cookies and site storage)                      |
| `worktrees/`                      | Radar-managed Git worktrees, grouped by repository; not a disposable cache                 |
| `sessions.sqlite3`                | Project notes, sessions, drafts, transcripts, provider context, forks and subagent results |
| `note-images/`                    | Project-owned pasted originals and thumbnails, independent of chat attachments             |
| `media/`, `attachments/`          | Saved tool media and snapshots of files attached to prompts                                |
| `auth.json`, `image-api-key.json` | OAuth credentials and the optional image API key                                           |
| `instance.lock`                   | Prevents concurrent writes by two app instances                                            |

### Migrating from Orbit

Radar does not import Orbit data on startup. **Quit both apps** and back up
the entire `$XDG_CONFIG_HOME/orbit` directory (default `~/.config/orbit`),
including credentials, SQLite sidecar files and any uncommitted work in
`worktrees/`. Keep that backup private.

Run this once in a terminal. It moves the whole directory and leaves a link
for absolute paths in old sessions, attachments and Git worktree registrations.

```sh
(
  set -e
  case ${XDG_CONFIG_HOME:-} in
    /*) cd "$XDG_CONFIG_HOME" ;;
    *)  cd "$HOME/.config" ;;
  esac
  if [ -e radar ] || [ -L radar ]; then
    echo "Radar data already exists. Nothing moved." >&2
    exit 1
  fi
  mv -T -- orbit radar
  ln -sT radar orbit
)
```

If you already launched Radar, move its directory aside first. The two
session databases cannot be merged by copying files over each other.
Leave your project checkouts in place; renaming the GitHub repository
does not require renaming local directories.
Keep the `orbit -> radar` link and use only Radar from now on. If the link
step fails, your data is in `radar`; retry just the `ln` command from the
same config directory.

For each Orbit-managed Git worktree, run the following **inside that
worktree** to transfer its management marker. This does not change the
branch or working files.

```sh
gitdir=$(git rev-parse --absolute-git-dir) &&
  mv -n -- "$gitdir/orbit-created" "$gitdir/radar-created"
```

If you installed custom dictionaries, move them from `orbit/dictionaries/`
to `radar/dictionaries/` under `$XDG_DATA_HOME` (default `~/.local/share`).
Rename any `ORBIT_*` environment overrides to `RADAR_*`. The file index
cache rebuilds automatically.

Launch Radar and check your projects, a session with attachments and any
worktrees before retiring the backup.
