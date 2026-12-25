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

ff=https://github.com/yt-dlp/FFmpeg-Builds/releases/latest/download
t=ffmpeg-master-latest-linux64-gpl.tar.xz
get $ff/$t; get $ff/checksums.sha256
grep -E " $t\$" checksums.sha256 | sha256sum -c -
tar -xJf $t

install -m755 yt-dlp_linux "$dest/yt-dlp"
install -m755 deno "$dest/deno"
install -m755 ffmpeg-*/bin/ffmpeg ffmpeg-*/bin/ffprobe "$dest/"
cp ffmpeg-*/LICENSE.txt "$dest/ffmpeg-LICENSE.txt"
ls -lh "$dest"
