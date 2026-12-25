# Reelhaul

A desktop app for Windows and Linux that downloads video and audio with
[yt-dlp](https://github.com/yt-dlp/yt-dlp), checks channels and playlists on a schedule, and
converts files with ffmpeg. yt-dlp, ffmpeg, ffprobe and Deno come with it, so there is nothing
else to install.

![Pasting a link and watching it download](docs/media/download.gif)

## Install

> **No release is published yet.** Until the first one is, the
> [releases page](https://github.com/muzammil5539/ytdlp-ui-app/releases) is empty;
> [build from source](#build-from-source) instead.

Download from the [releases page](https://github.com/muzammil5539/ytdlp-ui-app/releases).

**Windows** — run `Reelhaul_<version>_x64-setup.exe`. The installer is not code-signed, so
SmartScreen shows *Windows protected your PC*. Click **More info**, then **Run anyway**. Only do
this for a file you got from the releases page.

**Linux, AppImage** (updates itself):

```bash
chmod +x Reelhaul_*_amd64.AppImage
./Reelhaul_*_amd64.AppImage
```

**Linux, Debian or Ubuntu** (22.04 or newer):

```bash
sudo apt install ./Reelhaul_*_amd64.deb
```

To check a download, put `SHA256SUMS.txt` from the same release next to it and run
`sha256sum --ignore-missing -c SHA256SUMS.txt`.

## Features

- **Queue** — videos, audio only, or whole playlists, with pause, resume, cancel and retry.
  Jobs survive a restart.
- **[Many sites](https://github.com/yt-dlp/yt-dlp/blob/master/supportedsites.md)** — whatever
  yt-dlp supports.
- **YouTube search** — search and download without opening a browser.
- **Schedules** — daily, every N minutes or hours, or once. Only new videos are fetched.
- **Convert** — MP4, MKV, WebM, GIF, MP3, M4A and Opus; lower the resolution, trim, or fit a
  file into a size. Originals are never changed.
- **Site logins** — use your browser's cookies or a `cookies.txt` for videos your account may
  watch. Copy-protected (DRM) streams cannot be downloaded.
- **Desktop** — tray, notifications, start at login, and an optional offer to download links
  you copy.
- **[Browser extension](extension/README.md)** — *Send to Reelhaul* from the right-click menu.

### Playlists

![Picking two videos from a playlist](docs/media/playlist.gif)

### Search

![Searching YouTube](docs/media/search.gif)

### Schedules

![Adding a daily schedule](docs/media/schedule.gif)

### Convert and trim

![Trimming a downloaded file to 15 seconds](docs/media/convert.gif)

## Examples

| To | Do this |
|---|---|
| Save only the audio | Paste the link, choose **Audio**, click **Download** |
| Get a channel's new videos every morning | **Schedules**: paste `https://www.youtube.com/@channel/videos`, choose **Daily** and a time |
| Cut out 30 seconds | **Convert**: choose the file, set **Start** `1:00` and **End** `1:30` |
| Make a video fit a 25 MB limit | **Convert**: choose the file, set **Fit into (MB)** to `25` |

Schedules run while Reelhaul is open, including in the tray.

## Updating

- **The app:** *Settings → Check for updates* (Windows installer and AppImage). For the `.deb`,
  install the newer package over the old one.
- **yt-dlp:** if downloads start failing, use *Settings → Downloader engine → Update*.
  *Use previous version* undoes it.

## Coming from the old Python app

*Settings → Import from the old app*, then pick its folder (the one with `jobs.db`). History,
schedules and download records are copied, the old files are not changed, and unfinished
downloads arrive paused.

The Python version is still in this repository until the first Reelhaul release:
`uv sync && uv run python main.py`, with its notes in
[docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) and
[docs/RUN_AS_A_SERVICE.md](docs/RUN_AS_A_SERVICE.md).

## Responsible use

Download only what you have the right to: your own uploads, openly licensed work, or content
whose owner or site allows it. You are responsible for following each site's terms and your
local law.

## Build from source

Needs [Rust](https://rustup.rs), Node.js and, on Linux, the
[Tauri system packages](https://v2.tauri.app/start/prerequisites/). On Windows run the script
from Git Bash.

```bash
scripts/fetch-binaries.sh      # downloads the bundled tools and checks their SHA-256
cd src-tauri
npx @tauri-apps/cli@2 dev      # run
cargo test --workspace         # tests, no network
NO_STRIP=true npx @tauri-apps/cli@2 build   # installers
```

Releasing is described in [docs/RELEASING.md](docs/RELEASING.md).

## Credits and licences

Reelhaul is [MIT](LICENSE). The bundled tools have their own licences, listed in
[licenses/THIRD_PARTY.md](licenses/THIRD_PARTY.md).

The recordings show [Blender open movies](https://studio.blender.org/films/), © Blender
Foundation / Blender Studio. *Big Buck Bunny* and *Caminandes 3* are marked
[Creative Commons Attribution](https://creativecommons.org/licenses/by/3.0/) on their YouTube
pages. The other films appear by title and thumbnail; Blender Studio describes its work as
shared under an open and free licence.
