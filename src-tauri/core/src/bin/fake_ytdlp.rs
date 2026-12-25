//! Replays yt-dlp's output shapes so tests need no network. The URL picks the behaviour.
use std::io::Write;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!("2026.01.01");
        return;
    }
    if args.iter().any(|a| a == "-U") {
        println!("yt-dlp is up to date");
        return;
    }
    let url = args.last().cloned().unwrap_or_default();
    let after = |flag: &str| args.iter().position(|a| a == flag).map(|i| args[i + 1].clone());
    if args.iter().any(|a| a == "-J") {
        if url.starts_with("ytsearch") {
            // echoes the cookie option back so a test can see it was passed
            println!(r#"{{"entries":[{{"url":"https://full/a","title":"{}","duration":5}}]}}"#, after("--cookies").map_or("anonymous".into(), |c| std::fs::read_to_string(c).map_or("unreadable".into(), |t| format!("{} lines", t.lines().count()))));
        } else if url.contains("playlist") {
            println!(r#"{{"title":"Mix","entries":[{{"title":"A","url":"https://full/a"}},{{"title":"B","url":"abc123"}},null]}}"#);
        } else if url.contains("empty") {
            println!(r#"{{"title":"recommended","entries":[]}}"#);
        } else if url.contains("broken") {
            eprintln!("ERROR: Video unavailable");
            std::process::exit(1);
        } else {
            println!(r#"{{"title":"One clip"}}"#);
        }
        return;
    }
    let dir = after("-P").unwrap_or_else(|| ".".into());
    let progress = |done: u32| {
        println!(r#"PROGRESS {{"p":{{"status":"downloading","downloaded_bytes":{done},"total_bytes":100,"speed":10,"eta":1}},"i":{{"title":"Fake video"}}}}"#);
        std::io::stdout().flush().unwrap();
    };
    println!("PROGRESS {{broken");
    progress(25);
    if url.contains("slow") {
        // a grandchild, as ffmpeg is to yt-dlp; its pid is left for the test to check
        let mut child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--sleep").spawn().unwrap();
        std::fs::write(format!("{dir}/grandchild.pid"), child.id().to_string()).unwrap();
        let _ = child.wait();
    }
    if args.first().is_some_and(|a| a == "--sleep") {
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    if url.contains("forbidden") {
        eprintln!("ERROR: unable to download video data: HTTP Error 403: Forbidden");
        std::process::exit(1);
    }
    if url.contains("subs") && args.iter().any(|a| a == "--write-subs") {
        eprintln!("ERROR: Unable to download video subtitles for 'en': HTTP Error 429");
        std::process::exit(1);
    }
    if url.contains("nothing") {
        return;
    }
    let file = format!("{dir}/fake.mp4");
    std::fs::write(&file, b"video").unwrap();
    println!("FILE {file:?}");
    if url.contains("partly") {
        eprintln!("ERROR: one entry is private");
        std::process::exit(1);
    }
}
