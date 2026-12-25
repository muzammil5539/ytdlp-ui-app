//! `reelhaul://add?url=…`, which any web page can trigger. So it only ever proposes a web link;
//! the app asks before queueing it.
use crate::ytdlp::check_url;

pub fn incoming(link: &str) -> Option<String> {
    let link = url::Url::parse(link).ok()?;
    if link.scheme() != "reelhaul" || link.host_str() != Some("add") || link.as_str().len() > 4096 {
        return None;
    }
    let target = link.query_pairs().find(|(k, _)| k == "url")?.1;
    check_url(&target).ok().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_links_come_through() {
        assert_eq!(incoming("reelhaul://add?url=https%3A%2F%2Fa.test%2Fv%3Fx%3D1%26y%3D2%2B3"), Some("https://a.test/v?x=1&y=2+3".into()));
        for bad in [
            "reelhaul://add?url=file%3A%2F%2F%2Fetc%2Fpasswd",
            "reelhaul://add?url=--exec%3Drm",
            "reelhaul://add?url=javascript%3Aalert(1)",
            "reelhaul://add?url=https%3A%2F%2Fa.test%2F%0Ax",
            "reelhaul://run?url=https%3A%2F%2Fa.test",
            "reelhaul://add",
            "https://a.test",
            "not a link",
        ] {
            assert_eq!(incoming(bad), None, "{bad}");
        }
    }
}
