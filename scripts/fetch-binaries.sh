#!/usr/bin/env bash
# Downloads the tools the app bundles (Linux x86_64) and verifies their published SHA-256 sums.
set -euo pipefail
dest="$(cd "$(dirname "$0")/.." && pwd)/src-tauri/binaries"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$dest"
cd "$tmp"
get() { curl -fsSL --retry 3 -O "$1"; }

yt=https://github.com/yt-dlp/yt-dlp/releases/latest/download
get $yt/yt-dlp_linux; get $yt/SHA2-256SUMS
grep -E ' yt-dlp_linux$' SHA2-256SUMS | sha256sum -c -

deno=https://github.com/denoland/deno/releases/latest/download
z=deno-x86_64-unknown-linux-gnu.zip
get $deno/$z; get $deno/$z.sha256sum
sha256sum -c $z.sha256sum
unzip -q $z

# A pinned release-branch build, so what ships is what was tested. Month-end tags are kept upstream
# for two years; to move on, change the tag, the file name and its sum together.
ff=https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45
t=ffmpeg-n8.1.3-1018-g945159fc5b-linux64-gpl-8.1.tar.xz
get $ff/$t
echo "3bd3f0fbc19de29dc1ab395ca8539cd4f202d6a95be6a7ff7a8e2ddb966f92da  $t" | sha256sum -c -
tar -xJf $t

install -m755 yt-dlp_linux "$dest/yt-dlp"
install -m755 deno "$dest/deno"
install -m755 ffmpeg-*/bin/ffmpeg ffmpeg-*/bin/ffprobe "$dest/"
cp ffmpeg-*/LICENSE.txt "$dest/ffmpeg-LICENSE.txt"
ls -lh "$dest"
