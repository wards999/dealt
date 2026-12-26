# 0001. Updates on request, never by themselves

Date: 2026-12-26. Status: accepted. The same model as Glance and Vault.

**Settings, Updates, Check for updates** makes one request to GitHub for the list of
releases. Nothing is asked or fetched at the start, on a timer or in the background.

**Choosing** (`core/src/update.rs`): the newest release that is not a draft or a
pre-release, whose tag `vX.Y.Z` is above the running version by number, and that has this
computer's file (`Dealt-X.Y.Z-windows.exe` or `Dealt-X.Y.Z-mac.dmg`) with a SHA-256 from
GitHub and an address in this repository. The page never names a file or an address: it can
only ask to install what was found.

**Trust**: the download must match that SHA-256, or nothing is changed. There is no paid
signing certificate, so whoever controls the GitHub account controls updates.

**Installing** (`src-tauri/src/update.rs`): the new version is written beside the old one,
the old one is renamed, and the new one takes its name. If any step fails, the old one gets
its name back. On a Mac the app is copied out of the disk image and `codesign --verify` must
pass. Then the app closes the usual way and starts the new version. If a message is still
held for undo or being saved, the app stays open and the new version starts the next time.

**Releases**: a tag builds a draft with these file names and fails if it is not the version in
`src-tauri/Cargo.toml`. The draft is published by hand.

`DEALT_UPDATE_FEED` points the check at another list, to try all this without a release.

**Known gap**: Windows' list of installed apps keeps showing the version first installed.
