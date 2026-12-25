//! Decides which clipboard text is worth offering. The text is never stored or logged elsewhere.
use crate::ytdlp::check_url;
use std::collections::HashSet;

#[derive(Default)]
pub struct Watcher {
    primed: bool,
    seen: HashSet<String>,
}

impl Watcher {
    /// Feed it each reading while watching is on. What was already copied when watching
    /// started is ignored, and each link is offered once.
    pub fn see(&mut self, text: &str) -> Option<String> {
        let first = !std::mem::replace(&mut self.primed, true);
        let link = check_url(text).ok()?;
        (self.seen.insert(link.to_owned()) && !first).then(|| link.to_owned())
    }

    pub fn off(&mut self) {
        *self = Watcher::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_each_new_link_once_and_nothing_copied_beforehand() {
        let mut w = Watcher::default();
        assert_eq!(w.see("https://a/old"), None);
        assert_eq!(w.see("a password"), None);
        assert_eq!(w.see(" https://a/new "), Some("https://a/new".into()));
        assert_eq!(w.see("https://a/new"), None);
        assert_eq!(w.see("https://a/old"), None);
        w.off();
        assert_eq!(w.see("https://a/later"), None);
    }
}
