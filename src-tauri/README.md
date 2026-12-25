# Reelhaul (Rust/Tauri app)

```bash
./scripts/fetch-binaries.sh        # yt-dlp, Deno, ffmpeg, ffprobe (checksummed, Linux x86_64)
cd src-tauri
cargo test --workspace             # no network; needs ffmpeg on PATH for one test
cargo run --features tauri/custom-protocol
```

`core/` holds the queue, scheduler, process control and yt-dlp/ffmpeg handling, without Tauri.
`src/main.rs` is the window, tray and desktop commands. The UI is `../ui/index.html`.
