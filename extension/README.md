# Send to Reelhaul

Adds "Send to Reelhaul" to the right-click menu and a toolbar button. The link opens the app
through `reelhaul://`, and the app asks before downloading anything.

Install the app first (or run it once from the AppImage) so the system knows the link type.

## Load it

- **Chrome, Edge, Brave, Chromium:** open `chrome://extensions`, turn on *Developer mode*,
  choose *Load unpacked* and pick this folder.
- **Firefox:** open `about:debugging#/runtime/this-firefox`, choose *Load Temporary Add-on* and
  pick `manifest.json`. It stays until Firefox closes; a permanent install needs a signed
  package from addons.mozilla.org.

## Package it

Run `scripts/package-extension.sh` and upload the zip from `dist/` to the Chrome Web Store or
addons.mozilla.org. Neither upload is automated here.
