//! Explicit saves for the development browser's single regular profile.
//! These are ordered placeholders. Restoring them never activates a link.

use std::path::Path;

use rustriva_core::WebAddress;
use rustriva_store::{Receipt, Store, StoreError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const REGULAR: u128 = 1;
const VERSION: u8 = 1;
const INVALID: &str = "Invalid or unsupported saved workspace data.";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub name: String,
    pub selected: usize,
    pub tabs: Vec<Option<String>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Book {
    pub language: String,
    pub active: usize,
    pub layouts: Vec<Layout>,
}

impl Default for Book {
    fn default() -> Self {
        Self {
            language: "en".into(),
            active: 0,
            layouts: vec![Layout {
                name: "Personal".into(),
                selected: 0,
                tabs: vec![None],
            }],
        }
    }
}

impl Book {
    fn validate(&self) -> Result<(), String> {
        if !matches!(self.language.as_str(), "en" | "it")
            || self.layouts.len() > 16
            || self.active >= self.layouts.len()
        {
            return Err(INVALID.into());
        }
        let mut remaining = 48;
        for layout in &self.layouts {
            if layout.name.is_empty()
                || layout.name.trim() != layout.name
                || layout.name.chars().any(char::is_control)
                || layout.name.chars().count() > 40
                || layout.tabs.len() > remaining
                || layout.selected >= layout.tabs.len()
            {
                return Err(INVALID.into());
            }
            remaining -= layout.tabs.len();
            for raw in layout.tabs.iter().flatten() {
                if raw.len() > 4096 || WebAddress::parse(raw).is_none_or(|url| url.as_str() != raw)
                {
                    return Err(INVALID.into());
                }
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved<T> {
    version: u8,
    intent: u128,
    book: T,
}

pub struct Profile {
    store: Store,
    revision: u64,
}

impl Profile {
    pub fn open(dir: &Path) -> Result<(Self, Book), String> {
        let store = Store::open(dir, REGULAR).map_err(problem)?;
        let snapshot = store.load(REGULAR).map_err(problem)?;
        let revision = snapshot.revision;
        let book = if revision == 0 && snapshot.payload.is_empty() {
            Book::default()
        } else {
            let base = revision.checked_sub(1).ok_or(INVALID)?;
            if snapshot.payload.len() > 1024 * 1024 {
                return Err(INVALID.into());
            }
            let saved: Saved<Book> =
                serde_json::from_slice(&snapshot.payload).map_err(|_| INVALID)?;
            if saved.version != VERSION {
                return Err(INVALID.into());
            }
            saved.book.validate()?;
            // Confirm the exact snapshot and revision against the local
            // receipt. No second copy of tab addresses goes in the ledger.
            let digest = Sha256::digest(&snapshot.payload);
            let receipt = store
                .lookup(REGULAR, saved.intent, base, &digest)
                .map_err(problem)?;
            if receipt != Some(Receipt { revision }) {
                return Err(INVALID.into());
            }
            saved.book
        };
        Ok((Self { store, revision }, book))
    }

    /// Call only for an explicit save from the regular browser window.
    pub fn save(&mut self, book: &Book) -> Result<(), String> {
        book.validate()?;
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| "Cannot allocate a save identifier.")?;
        let intent = u128::from_be_bytes(bytes);
        let payload = serde_json::to_vec(&Saved {
            version: VERSION,
            intent,
            book,
        })
        .map_err(|_| INVALID)?;
        let digest = Sha256::digest(&payload);
        let outcome = self
            .store
            .commit(REGULAR, intent, self.revision, &digest, &payload)
            .map_err(problem)?;
        self.revision = outcome.receipt().revision;
        Ok(())
    }
}

fn problem(error: StoreError) -> String {
    match error {
        StoreError::ProfileInUse => "The profile is already in use.",
        StoreError::DiskFull => "Storage is full.",
        StoreError::OutcomeUnknown => "Save outcome unknown. Reopen the profile to check.",
        StoreError::RecoveryRequired | StoreError::IntentMismatch => INVALID,
        _ => "The profile is unavailable.",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, process};
    use tempfile::tempdir;

    #[test]
    fn restart_preserves_duplicate_occurrences_and_both_selections() {
        let dir = tempdir().unwrap();
        let (mut profile, mut book) = Profile::open(dir.path()).unwrap();
        assert_eq!(book.language, "en");
        assert_eq!(book.layouts[0].name, "Personal");
        assert_eq!(book.layouts[0].tabs, [None]);
        let tab = Some("https://example.test/".to_owned());
        book.layouts[0].tabs.push(tab.clone());
        book.layouts[0].selected = 1;
        book.layouts.push(Layout {
            name: "Studio".into(),
            selected: 2,
            tabs: vec![tab.clone(), None, tab.clone()],
        });
        book.language = "it".into();
        book.active = 1;
        profile.save(&book).unwrap();
        drop(profile);
        let (_, restored) = Profile::open(dir.path()).unwrap();
        assert_eq!(restored.language, "it");
        assert_eq!(restored.active, 1);
        assert_eq!(restored.layouts[0].selected, 1);
        assert_eq!(restored.layouts[1].selected, 2);
        assert_eq!(restored.layouts[1].tabs, [tab.clone(), None, tab]);
    }

    #[test]
    fn invalid_changes_leave_the_previous_save_intact() {
        let dir = tempdir().unwrap();
        let (mut profile, mut book) = Profile::open(dir.path()).unwrap();
        profile.save(&book).unwrap();
        for name in [
            "",
            " leading",
            "trailing ",
            "control\ncharacter",
            &"ä".repeat(41),
        ] {
            book.layouts[0].name = name.into();
            assert!(profile.save(&book).is_err());
        }
        book.layouts[0].name = "ä".repeat(40);
        let origin = "https://example.test/";
        for address in [
            "https://user:private-canary@example.test/",
            "https://EXAMPLE.test",
            "file:///test",
            "javascript:void(0)",
            &format!("{origin}{}", "a".repeat(4097 - origin.len())),
        ] {
            book.layouts[0].tabs[0] = Some(address.into());
            assert_eq!(profile.save(&book).unwrap_err(), INVALID);
        }
        book.layouts[0].tabs[0] = Some(format!("{origin}{}", "a".repeat(4096 - origin.len())));
        assert!(book.validate().is_ok());
        book.layouts[0].selected = 1;
        assert!(profile.save(&book).is_err());
        drop(profile);
        let (profile, restored) = Profile::open(dir.path()).unwrap();
        assert_eq!(profile.revision, 1);
        assert_eq!(restored.layouts[0].name, "Personal");
        assert_eq!(restored.layouts[0].tabs, [None]);
    }

    #[test]
    fn limits_apply_across_workspaces() {
        let mut book = Book::default();
        book.layouts[0].tabs = vec![None; 3];
        book.layouts.resize(16, book.layouts[0].clone());
        assert!(book.validate().is_ok());
        book.layouts[15].tabs.push(None);
        assert!(book.validate().is_err());
        book.layouts[15].tabs.clear();
        assert!(book.validate().is_err());
        book = Book::default();
        book.layouts.resize(17, book.layouts[0].clone());
        assert!(book.validate().is_err());
        book.layouts.pop();
        book.active = 16;
        assert!(book.validate().is_err());
        book.active = 0;
        book.language = "unsupported".into();
        assert!(book.validate().is_err());
        book.language = "en".into();
        book.layouts.clear();
        assert!(book.validate().is_err());
    }

    #[test]
    fn unsupported_or_inconsistent_saved_data_never_resets_the_profile() {
        for fault in ["version", "unexpected", "selection", "digest"] {
            let dir = tempdir().unwrap();
            let mut store = Store::open(dir.path(), REGULAR).unwrap();
            let mut data =
                serde_json::json!({"version": VERSION, "intent": 1, "book": Book::default()});
            match fault {
                "version" => data["version"] = 2.into(),
                "unexpected" => data["book"]["layouts"][0]["private"] = true.into(),
                "selection" => data["book"]["active"] = 1.into(),
                _ => {}
            }
            let payload = serde_json::to_vec(&data).unwrap();
            let mut digest = Sha256::digest(&payload);
            if fault == "digest" {
                digest[0] ^= 1;
            }
            store.commit(REGULAR, 1, 0, &digest, &payload).unwrap();
            drop(store);
            assert!(Profile::open(dir.path()).is_err());
            let recovered = Store::open(dir.path(), REGULAR).unwrap();
            assert!(recovered.load(REGULAR).unwrap().payload == payload);
        }
    }

    #[test]
    fn interrupted_session_keeps_only_explicit_saves() {
        if env::var_os("RUSTRIVA_TEST_SAVED_CHILD").is_some() {
            assert!(Path::new("profile.sqlite").is_file());
            let (mut profile, mut book) = Profile::open(Path::new(".")).unwrap();
            book.layouts[0].name = "Saved".into();
            let mut session = crate::session::Session::from_book(book);
            let tab = session.tab().id;
            session.get_mut(tab).unwrap().title = "private-canary-title".into();
            profile.save(&session.book()).unwrap();
            session.create("private-canary-unsaved".into()).unwrap();
            process::exit(73);
        }
        let dir = tempdir().unwrap();
        drop(Profile::open(dir.path()).unwrap());
        let result = process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "saved::tests::interrupted_session_keeps_only_explicit_saves",
            ])
            .current_dir(dir.path())
            .env("RUSTRIVA_TEST_SAVED_CHILD", "1")
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(73));
        let (profile, restored) = Profile::open(dir.path()).unwrap();
        assert_eq!(restored.layouts[0].name, "Saved");
        assert_eq!(profile.revision, 1);
        drop(profile);
        for file in fs::read_dir(dir.path()).unwrap() {
            let data = fs::read(file.unwrap().path()).unwrap();
            let canary = b"private-canary";
            assert!(!data.windows(canary.len()).any(|part| part == canary));
        }
    }
}
