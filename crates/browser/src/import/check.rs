use super::{Counts, Destination, Inputs, Receipt};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

pub(super) fn fixture(port: u16) -> Inputs {
    let origin = format!("http://127.0.0.1:{port}");
    let local = |s: &str| {
        s.replace("https://example.org", &origin)
            .replace("https://example.net", &origin)
            .into_bytes()
    };
    Inputs {
        html: Some(local(include_str!("../../../../fixtures/favorites.html"))),
        json: Some(local(include_str!("../../../../fixtures/session-v1.json"))),
    }
}

#[derive(Default)]
pub struct Measurements {
    pub(super) cancellations: usize,
    applied: usize,
    undone: usize,
    first: Option<Receipt>,
    apply_us: u64,
    reopen_us: u64,
    undo_us: u64,
}

impl Measurements {
    pub(super) fn applied(&mut self, receipt: Receipt, apply: Duration, reopen: Duration) {
        if self.first.is_none() {
            self.first = Some(receipt);
            self.apply_us = apply.as_micros() as u64;
            self.reopen_us = reopen.as_micros() as u64;
        }
        self.applied += 1;
    }

    pub(super) fn undone(&mut self, elapsed: Duration) {
        if self.undone == 0 {
            self.undo_us = elapsed.as_micros() as u64
        }
        self.undone += 1;
    }

    pub fn verify(&self, path: &Path) -> Result<Value, String> {
        let failure = "The import check could not verify recovery.";
        let profile = self.first.ok_or(failure)?.profile;
        let db = Destination::open(path, profile).map_err(|_| failure)?;
        let state = db.status().map_err(|_| failure)?;
        let history = db.history().map_err(|_| failure)?;
        let [second, first] = history.as_slice() else {
            return Err(failure.into());
        };
        let expected = Counts {
            folders: 3,
            favorites: 4,
            skipped_links: 1,
            layouts: 2,
            tabs: 4,
            groups: 1,
            pinned: 1,
        };
        if self.cancellations != 1
            || self.applied != 2
            || self.undone != 2
            || state.revision != 4
            || state.active_batches != 0
            || state.counts != Counts::default()
            || self.first.map(|r| r.batch) != Some(first.batch)
            || first.batch == second.batch
            || first.counts != expected
            || second.counts != expected
            || first.undone_at != Some(4)
            || second.undone_at != Some(3)
            || db.read(first.batch).map_err(|_| failure)?.is_some()
            || db.read(second.batch).map_err(|_| failure)?.is_some()
        {
            return Err(failure.into());
        }
        let c = first.counts;
        Ok(
            json!({"folders":c.folders,"favorites":c.favorites,"skipped_links":c.skipped_links,
            "layouts":c.layouts,"tabs":c.tabs,"active_batches":state.active_batches,
            "apply_us":self.apply_us,"reopen_us":self.reopen_us,"undo_us":self.undo_us}),
        )
    }
}
