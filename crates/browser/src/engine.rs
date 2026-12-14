//! Admission of asynchronous engine results for a single desktop window.
//! Every outstanding read owns its generation. Even A -> B -> A cannot make a
//! retired read current again. Native callbacks must never supply durable IDs.

use serde_json::Value;
use std::sync::Arc;

const STALE: &str = "Page changed or control unavailable. Request a fresh snapshot.";

#[derive(Clone)]
pub struct Read {
    tab: u32,
    token: Arc<()>,
}

#[derive(Default)]
struct Channel(Arc<()>);

impl Channel {
    fn begin(&mut self, tab: u32) -> Read {
        self.0 = Arc::new(());
        Read {
            tab,
            token: self.0.clone(),
        }
    }

    fn accepts(&self, tab: u32, read: &Read) -> bool {
        tab == read.tab && Arc::ptr_eq(&self.0, &read.token)
    }
}

struct Snapshot {
    tab: u32,
    nonce: String,
    first: u32,
    count: u32,
}

/// Each snapshot reserves fresh public indices. Web pages only know local
/// indices, so a client holding an older number cannot click a replacement.
#[derive(Default)]
pub struct Controller {
    titles: Channel,
    documents: Channel,
    snapshot: Option<Snapshot>,
    next_index: u32,
}

impl Controller {
    pub fn invalidate(&mut self) {
        self.titles = Channel::default();
        self.documents = Channel::default();
        self.snapshot = None;
    }

    pub fn read_title(&mut self, tab: u32) -> Read {
        self.titles.begin(tab)
    }

    pub fn accept_title(&self, tab: u32, read: &Read) -> bool {
        self.titles.accepts(tab, read)
    }

    pub fn read_document(&mut self, tab: u32) -> Read {
        self.snapshot = None;
        self.documents.begin(tab)
    }

    pub fn finish(
        &mut self,
        tab: u32,
        read: Read,
        nonce: Option<String>,
        mut value: Value,
    ) -> Result<Value, String> {
        if !self.documents.accepts(tab, &read) || value.get("ok") != Some(&Value::Bool(true)) {
            return Err(STALE.into());
        }
        self.documents = Channel::default();
        if let Some(nonce) = nonce {
            let controls = value
                .get_mut("controls")
                .and_then(Value::as_array_mut)
                .filter(|items| items.len() <= 60)
                .ok_or(STALE)?;
            let count = controls.len() as u32;
            let first = self.next_index;
            let end = first
                .checked_add(count)
                .ok_or("Restart the agent session.")?;
            for (i, control) in controls.iter_mut().enumerate() {
                if control.get("index").and_then(Value::as_u64) != Some(i as u64) {
                    return Err(STALE.into());
                }
                control["index"] = Value::from(first + i as u32);
            }
            self.next_index = end;
            self.snapshot = Some(Snapshot {
                tab,
                nonce,
                first,
                count,
            });
        }
        Ok(value)
    }

    pub fn consume(&mut self, tab: u32, index: u32) -> Result<(String, u32), String> {
        let saved = self.snapshot.take().filter(|s| s.tab == tab).ok_or(STALE)?;
        let local = index
            .checked_sub(saved.first)
            .filter(|i| *i < saved.count)
            .ok_or(STALE)?;
        Ok((saved.nonce, local))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn form() -> Value {
        json!({"ok":true, "controls":[{"index":0},{"index":1}]})
    }

    #[test]
    fn old_title_and_document_cannot_win_after_a_round_trip() {
        let mut c = Controller::default();
        let title = c.read_title(2);
        let document = c.read_document(2);
        c.invalidate();
        c.read_title(4);
        c.invalidate();
        let newest = c.read_title(2);
        let current = c.read_document(2);
        assert!(!c.accept_title(2, &title));
        assert!(c.accept_title(2, &newest));
        assert!(c.finish(2, document, Some("old".into()), form()).is_err());
        assert!(c.finish(2, current, Some("current".into()), form()).is_ok());
        assert_eq!(c.consume(2, 1).unwrap(), ("current".into(), 1));
    }

    #[test]
    fn identical_controls_never_reuse_indices_and_attempts_consume_them() {
        let mut c = Controller::default();
        for first in [0, 2, 4] {
            let read = c.read_document(3);
            let page = c.finish(3, read, Some("test".into()), form()).unwrap();
            assert_eq!(page["controls"][0]["index"], first);
            if first == 0 {
                continue;
            }
            if first == 2 {
                assert!(c.consume(3, 0).is_err());
            }
            if first == 4 {
                assert_eq!(c.consume(3, 5).unwrap().1, 1);
            }
            assert!(c.consume(3, first).is_err());
        }
    }

    #[test]
    fn stale_same_tab_reads_and_malformed_results_cannot_grant_access() {
        let mut c = Controller::default();
        let before = c.read_title(2);
        let after = c.read_title(2);
        assert!(!c.accept_title(2, &before));
        assert!(!c.accept_title(3, &after));
        let initial = c.read_document(2);
        let newer = c.read_document(2);
        assert!(c.finish(2, initial, Some("x".into()), form()).is_err());
        assert!(
            c.finish(
                2,
                newer,
                Some("y".into()),
                json!({"ok":true,"controls":[{"index":1}]})
            )
            .is_err()
        );
        assert!(c.consume(2, 0).is_err());
        c.next_index = u32::MAX;
        let last = c.read_document(2);
        assert!(c.finish(2, last, Some("z".into()), form()).is_err());
    }
}
