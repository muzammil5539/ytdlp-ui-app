#!/usr/bin/env bash
# Downloads the tools the app bundles and checks them against the sums below, so what ships is what
# was tested. Linux x86_64, or Windows x86_64 from Git Bash. To move to a newer tool, change its
# version and sum together.
set -euo pipefail
dest="$(cd "$(dirname "$0")/.." && pwd)/src-tauri/binaries"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$dest"
cd "$tmp"
# get <url> <sha256>
get() { curl -fsSL --retry 3 -O "$1"; echo "$2  ${1##*/}" | sha256sum -c -; }

yt=https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12
deno=https://github.com/denoland/deno/releases/download/v2.9.10
# month-end tags are kept upstream for two years
ff=https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45

case "$(uname -s)" in
  Linux)
    get $yt/yt-dlp_linux 57fb976d662123be366065e364f0f4a8924007c2988c7b1ca3b309201333cc7a
    get $deno/deno-x86_64-unknown-linux-gnu.zip 8ce63c0f2940d01c56d01c24669876398f2308ace98791f0648e882e09cb2b63
    get $ff/ffmpeg-n8.1.3-1018-g945159fc5b-linux64-gpl-8.1.tar.xz 3bd3f0fbc19de29dc1ab395ca8539cd4f202d6a95be6a7ff7a8e2ddb966f92da
    unzip -q deno-*.zip
    tar -xJf ffmpeg-*.tar.xz
    mv yt-dlp_linux yt-dlp
    x=""
    ;;
  MINGW*|MSYS*)
    get $yt/yt-dlp.exe 4ecf269cf8d492df9a1e5c8b52658a2b531bb18cb7739045229707fa3d8c76b6
    get $deno/deno-x86_64-pc-windows-msvc.zip a450f28de01bcad49005eb4a1963883e871c19a0a1f642292882e5d079f3482d
    get $ff/ffmpeg-n8.1.3-1018-g945159fc5b-win64-gpl-8.1.zip 69f58130894c67902d03a475cc3faec8ed621118f803b32a954d430035762264
    # Git Bash has no dependable unzip; Windows' own tar reads zip files
    wtar="$(cygpath -u "$SYSTEMROOT")/System32/tar.exe"
    "$wtar" -xf deno-*.zip
    "$wtar" -xf ffmpeg-*.zip
    x=.exe
    ;;
  *) echo "Only Linux and Windows are supported." >&2; exit 1 ;;
esac

for f in yt-dlp$x deno$x ffmpeg-*/bin/ffmpeg$x ffmpeg-*/bin/ffprobe$x; do
  cp "$f" "$dest/"
  chmod +x "$dest/${f##*/}"
done
cp ffmpeg-*/LICENSE.txt "$dest/ffmpeg-LICENSE.txt"
ls -l "$dest"
