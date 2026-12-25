#!/usr/bin/env bash
# Zips the browser extension for store upload. The same folder loads unpacked for development.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
version=$(grep -oP '"version": "\K[^"]+' "$root/extension/manifest.json")
mkdir -p "$root/dist"
out="$root/dist/send-to-reelhaul-$version.zip"
rm -f "$out"
(cd "$root/extension" && zip -q "$out" manifest.json background.js icon.png)
echo "$out"
