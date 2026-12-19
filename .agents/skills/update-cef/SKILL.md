---
name: update-cef
description: Update Orbit's Chromium Embedded Framework (CEF) to the latest stable Linux x86-64 build, keep Nix and AppImage in sync, and verify sandboxed Alloy browsing.
---

# Update CEF

Read [browser packaging and checks](../../../docs/browser.md#packaging-and-checks)
and the [browser decision record](../../../docs/adr/0005-browser.md#cef-upgrades).
Work from the repository root.

## Select and verify the archive

Use the [official CEF builds](https://cef-builds.spotifycdn.com/index.html).
Choose the highest numeric **stable** CEF version with a Linux x86-64
**minimal** archive, breaking ties by numeric Chromium version. An older
branch can have a newer upload. Don't switch to a beta without approval.

```bash
set -eo pipefail
release=$(curl -fsSL https://cef-builds.spotifycdn.com/index.json | jq -ce '
  [.linux64.versions[] | select(.channel == "stable")
   | select(.cef_version | test("^[0-9]+\\.[0-9]+\\.[0-9]+\\+"))
   | {cef_version, chromium_version, file: (.files[] | select(.type == "minimal"))}]
  | max_by((.cef_version | split("+")[0] | split(".") | map(tonumber)),
           (.chromium_version | split(".") | map(tonumber)))
')
jq . <<<"$release"
```

Compare both version numbers with `cef` in [flake.nix](../../../flake.nix)
in the same order. A newer Chromium build can reuse a CEF version. If
already current, report the result without editing. Never downgrade on a
stale or incomplete index. For an upgrade, continue in the same Bash shell:

```bash
name=$(jq -er .file.name <<<"$release")
archive=$(nix store prefetch-file --json "https://cef-builds.spotifycdn.com/$name")
jq . <<<"$archive"
printf '%s  %s\n' "$(jq -er .file.sha1 <<<"$release")" "$(jq -er .storePath <<<"$archive")" | sha1sum -c -
```

Stop on a mismatch. The published SHA-1 checks the download against the
index; pin the **SHA-256 SRI** `hash` returned by Nix for the compressed file.

## Update the shared pin

- Split `cef_version` as `<version>+g<gitRevision>+chromium-<chromiumVersion>`.
  Set those three fields and `srcHashes.${system}` in the `cef-binary` override.
  Don't update all of nixpkgs or the Rust toolchain for a CEF bump.
- [Nix](../../../browser/default.nix) builds the wrapper and helper against
  `cef`. [AppImage](../../../packaging/appimage/build.sh) must keep using
  the same unmodified archive via `cef.src`, not the Nix-patched libraries.
  Check the distribution's README, Release and Resources against both layouts.
  Revisit the install-phase filter for obsolete ANGLE libraries when the
  archive layout or nixpkgs changes.
- Check relevant [CEF fixes](https://github.com/chromiumembedded/cef/issues)
  against the selected Git revision and Chromium sources. Adapt the helper
  to API changes without disabling the sandbox or changing windowless Alloy.
  Retire workarounds only with evidence and a passing regression check.
  Update the decision record if behavior or workarounds change.

## Verify and report

Run as a regular user with Chromium's Linux sandbox available. Re-enter
the dev shell so the tests use the rebuilt helper.

```bash
nix build --no-link .#browser
inputs=$(nix build --no-link --print-out-paths .#appimage-inputs)
test "$(readlink -f "$inputs/cef.tar.bz2")" = "$(jq -er .storePath <<<"$archive")"
nix develop --command just browser-smoke
nix develop --command just verify
nix flake check
```

Confirm `native_browser_spa_link_keeps_rendering` passes: a real click must
produce the paint triggered by the soft-navigation entry, not just change
the URL. Never use `--no-sandbox`. For graphics changes on a Wayland desktop
also run `nix develop --command just smoke-gpu`.

Checking the archive isn't an AppImage runtime test. For packaging changes,
follow the [Ubuntu build instructions](../../../docs/development.md#publish-a-linux-appimage)
and [release smoke workflow](../../../.github/workflows/appimage.yml) where
available. Report the old and new CEF/Chromium versions, upstream evidence,
test results and anything not exercised. Don't publish or tag a release.
