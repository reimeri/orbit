![Orbit coding agent with a staged session open](assets/marketing/orbit-banner.png)

Orbit is a coding agent harness made for OpenAI models. It was created because the
codex CLI is limited by the terminal and the ChatGPT desktop app is slow garbage.

## Features

- Native rust executable (uses [iced](https://github.com/iced-rs/iced) under the hood)
  - Extremely fast
  - Light on system resources
- Very light base system instructions (~50 tokens)
- Code mode with essential tools
  - Shell
  - [Async questionnaires](docs/questionnaires.md)
  - Image viewing and generation
  - Web search
  - [Integrated browser](docs/browser.md)
  - Subagents
- [File tags](docs/file-tags.md) and [pasted or dropped attachments](docs/images.md#attach-files-to-chat)
- Spell checking
- Markdown and LaTeX rendering, with syntax highlighting for language-tagged code blocks
- [File previews](docs/file-previews.md) for PDF, text/code, Markdown, images, SVG, and CSV
- Image rendering from local and remote files
- Git worktrees for parallel sessions
- Skill support
- Durable sessions which allow resuming even after a crash

## Models

Orbit uses [ChatGPT/Codex subscription models](https://developers.openai.com/codex/models):
GPT-6.3 Astra, GPT-6.2 Sol (default), GPT-6.1 Terra, and GPT-6 Luna. All four
accept images. Astra also understands [audio](docs/images.md#native-audio)
from pasted or dropped recordings, `@` file tags and code-mode `audio()` calls.
Model availability depends on your plan and rollout. Set your preferred reasoning
effort and Fast mode per family in Settings → Models. When a family gets a
new model, existing sessions follow it and keep their own reasoning and speed
settings where supported. The [image generation
backend](docs/images.md#settings-and-credentials) is a separate choice.

## Install

Orbit requires x86_64 Linux, and only supports Wayland desktop.

### AppImage

Download the `.AppImage` [GitHub release](https://github.com/reimeri/orbit/releases).
In the download directory, using the filenames for your release:

```sh
chmod +x Orbit-*-x86_64.AppImage
./Orbit-*-x86_64.AppImage
```

For native audio, install FFmpeg (`ffprobe`) and coreutils (`timeout`).
For PDF previews, the AppImage uses the system’s Poppler utilities
(`poppler-utils` on Debian/Ubuntu/Fedora, `poppler` on Arch).

### Nix

With [Nix](https://nixos.org/download/) installed, run this command to install
Orbit from GitHub into your user profile (no clone needed):

```sh
nix --extra-experimental-features 'nix-command flakes' profile add github:reimeri/orbit
```

Launch **Orbit** from the desktop menu or run `orbit` in a terminal.

<details>
<summary>Declaratively in the NixOS configuration</summary>

For a declarative NixOS install, add Orbit as an input and package in your system flake (replace `hostname` with your configuration name):

```nix
{
  inputs.orbit = {
     url = "github:reimeri/orbit";
     inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = { nixpkgs, orbit, ... }: {
    nixosConfigurations.hostname = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        ./configuration.nix
        ({ pkgs, ... }: {
          environment.systemPackages = [
            orbit.packages.${pkgs.system}.default
          ];
        })
      ];
    };
  };
}
```

</details>

## Directories & Configuration

Orbit stores state under `$XDG_CONFIG_HOME/orbit` (default `~/.config/orbit`):

| Path                              | Contents                                                                                   |
| --------------------------------- | ------------------------------------------------------------------------------------------ |
| `settings.json`                   | Projects, favorites, layout and defaults                                                   |
| `browser/`                        | CEF state and per-project browser profiles (cookies and site storage)                      |
| `worktrees/`                      | Orbit-managed Git worktrees, grouped by repository; not a disposable cache                 |
| `sessions.sqlite3`                | Project notes, sessions, drafts, transcripts, provider context, forks and subagent results |
| `note-images/`                    | Project-owned pasted originals and thumbnails, independent of chat attachments             |
| `media/`, `attachments/`          | Saved tool media and snapshots of files attached to prompts                                |
| `auth.json`, `image-api-key.json` | OAuth credentials and the optional image API key                                           |
| `instance.lock`                   | Prevents concurrent writes by two app instances                                            |
