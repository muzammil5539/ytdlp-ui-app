# Releasing Reelhaul

A pushed version tag builds the Windows installer, the AppImage and the .deb, and puts them in a
**draft** release. Nothing reaches users until you publish it.

## Once: make the updater key

The app only installs updates signed with your key. Make it yourself, on your own machine:

    npx @tauri-apps/cli@2 signer generate -w ~/.tauri/reelhaul.key

Give it a password when asked.

- **Back up** `~/.tauri/reelhaul.key` and the password, somewhere off this machine. If either is
  lost, installed copies can never be updated again; users would have to reinstall by hand.
- Never commit the key or paste it into an issue, a chat or a log.

Then in the GitHub repository, under *Settings → Secrets and variables → Actions*:

| Kind | Name | Value |
|---|---|---|
| Secret | `TAURI_SIGNING_PRIVATE_KEY` | the contents of `reelhaul.key` |
| Secret | `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | the password |
| Variable | `TAURI_UPDATER_PUBKEY` | the contents of `reelhaul.key.pub` |

## Each release

1. Set `version` in `src-tauri/Cargo.toml`, run `cargo test` there so `Cargo.lock` follows, and commit.
2. Tag it `v` + that version, e.g. `v0.2.0`, and push the tag. The build stops if they differ.
3. Open the draft under *Releases*. Install each package on a clean machine and try one download
   and one conversion.
4. Publish. `latest.json` in the release is what installed apps read.

## What updates itself

- **Windows installer and AppImage:** *Settings → Check for updates*.
- **.deb:** not updated by the app; *Check for updates* says to install the newer .deb over it.

The check reads the latest **published** release of a **public** repository. A draft, a
pre-release or a private repository is invisible to it.

The installers are not code-signed, so Windows SmartScreen warns on first run.

## Updating a bundled tool

Versions and checksums are in `scripts/fetch-binaries.sh`. Change both together, update
`licenses/THIRD_PARTY.md` to match, and run `cargo test`.
