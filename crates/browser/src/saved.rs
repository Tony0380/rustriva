//! Explicit saves for the development browser's single regular profile.
//! These are ordered placeholders. Restoring them never activates a link.

use std::path::Path;

use rustriva_core::WebAddress;
use rustriva_store::{Receipt, Store, StoreError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const REGULAR: u128 = 1;
const VERSION: u8 = 2;
const INVALID: &str = "Invalid or unsupported saved workspace data.";

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SavedTab {
    pub id: u32,
    pub address: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub id: u32,
    pub name: String,
    pub selected: usize,
    pub tabs: Vec<SavedTab>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Book {
    pub issued: u32,
    pub language: String,
    pub active: usize,
    pub layouts: Vec<Layout>,
}

impl Default for Book {
    fn default() -> Self {
        Self {
            issued: 2,
            language: "en".into(),
            active: 0,
            layouts: vec![Layout {
                id: 1,
                name: "Personal".into(),
                selected: 0,
                tabs: vec![SavedTab {
                    id: 2,
                    address: None,
                }],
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
        let mut seen = std::collections::HashSet::new();
        let mut fresh = |id| id > 0 && id <= self.issued && seen.insert(id);
        let mut remaining = 48;
        for layout in &self.layouts {
            if !fresh(layout.id)
                || layout.name.is_empty()
                || layout.name.trim() != layout.name
                || layout.name.chars().any(char::is_control)
                || layout.name.chars().count() > 40
                || layout.tabs.len() > remaining
                || layout.selected >= layout.tabs.len()
            {
                return Err(INVALID.into());
            }
            remaining -= layout.tabs.len();
            for tab in &layout.tabs {
                if !fresh(tab.id) {
                    return Err(INVALID.into());
                }
                let Some(raw) = &tab.address else { continue };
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

// Version one stored only positions. Preserve its exact order and assign the
// IDs the previous runtime would have used. Upgrade only on an explicit Save.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyBook {
    language: String,
    active: usize,
    layouts: Vec<LegacyLayout>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyLayout {
    name: String,
    selected: usize,
    tabs: Vec<Option<String>>,
}

fn decode(bytes: &[u8]) -> Result<Saved<Book>, String> {
    #[derive(Deserialize)]
    struct Header {
        version: u8,
    }
    let header: Header = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    match header.version {
        VERSION => serde_json::from_slice(bytes).map_err(|_| INVALID.into()),
        1 => {
            let legacy: Saved<LegacyBook> = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
            // The one MiB record bound also bounds the number of allocated IDs.
            let mut issued = 0;
            let mut issue = || {
                issued += 1;
                issued
            };
            let layouts = legacy
                .book
                .layouts
                .into_iter()
                .map(|layout| Layout {
                    id: issue(),
                    name: layout.name,
                    selected: layout.selected,
                    tabs: layout
                        .tabs
                        .into_iter()
                        .map(|address| SavedTab {
                            id: issue(),
                            address,
                        })
                        .collect(),
                })
                .collect();
            Ok(Saved {
                version: VERSION,
                intent: legacy.intent,
                book: Book {
                    issued,
                    language: legacy.book.language,
                    active: legacy.book.active,
                    layouts,
                },
            })
        }
        _ => Err(INVALID.into()),
    }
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
            let saved = decode(&snapshot.payload)?;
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
        assert_eq!(book.layouts[0].tabs.len(), 1);
        assert!(book.layouts[0].tabs[0].address.is_none());
        let tab = Some("https://example.test/".to_owned());
        book.issued = 7;
        book.layouts[0].tabs.push(SavedTab {
            id: 3,
            address: tab.clone(),
        });
        book.layouts[0].selected = 1;
        book.layouts.push(Layout {
            id: 4,
            name: "Studio".into(),
            selected: 2,
            tabs: vec![
                SavedTab {
                    id: 5,
                    address: tab.clone(),
                },
                SavedTab {
                    id: 6,
                    address: None,
                },
                SavedTab {
                    id: 7,
                    address: tab.clone(),
                },
            ],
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
        assert_eq!(
            restored.layouts[1]
                .tabs
                .iter()
                .map(|t| t.address.clone())
                .collect::<Vec<_>>(),
            [tab.clone(), None, tab]
        );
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
            book.layouts[0].tabs[0].address = Some(address.into());
            assert_eq!(profile.save(&book).unwrap_err(), INVALID);
        }
        book.layouts[0].tabs[0].address =
            Some(format!("{origin}{}", "a".repeat(4096 - origin.len())));
        assert!(book.validate().is_ok());
        book.layouts[0].selected = 1;
        assert!(profile.save(&book).is_err());
        drop(profile);
        let (profile, restored) = Profile::open(dir.path()).unwrap();
        assert_eq!(profile.revision, 1);
        assert_eq!(restored.layouts[0].name, "Personal");
        assert_eq!(restored.layouts[0].tabs.len(), 1);
        assert!(restored.layouts[0].tabs[0].address.is_none());
    }

    #[test]
    fn limits_apply_across_workspaces() {
        let mut book = Book::default();
        book.layouts.clear();
        book.issued = 65;
        for i in 0..16 {
            let id = i * 4 + 1;
            book.layouts.push(Layout {
                id,
                name: "Group".into(),
                selected: 0,
                tabs: (1..=3)
                    .map(|d| SavedTab {
                        id: id + d,
                        address: None,
                    })
                    .collect(),
            });
        }
        assert!(book.validate().is_ok());
        book.layouts[15].tabs.push(SavedTab {
            id: 65,
            address: None,
        });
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
                "version" => data["version"] = 3.into(),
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
    fn old_records_upgrade_only_on_save_and_keep_the_original_receipt() {
        let dir = tempdir().unwrap();
        let mut store = Store::open(dir.path(), REGULAR).unwrap();
        let old = br#"{"version":1,"intent":77,"book":{"language":"it","active":0,"layouts":[{"name":"Sample","selected":1,"tabs":[null,"https://example.test/"]}]}}"#;
        let digest = Sha256::digest(old);
        store.commit(REGULAR, 77, 0, &digest, old).unwrap();
        drop(store);
        let (mut profile, book) = Profile::open(dir.path()).unwrap();
        assert_eq!(profile.store.load(REGULAR).unwrap().payload, old);
        assert_eq!(book.layouts[0].tabs[1].id, 3);
        assert_eq!(book.layouts[0].selected, 1);
        assert_eq!(book.language, "it");
        profile.save(&book).unwrap();
        assert_eq!(
            profile.store.lookup(REGULAR, 77, 0, &digest).unwrap(),
            Some(Receipt { revision: 1 })
        );
        drop(profile);
        let (profile, book) = Profile::open(dir.path()).unwrap();
        assert_eq!(profile.revision, 2);
        assert_eq!(book.issued, 3);
        assert_eq!(
            book.layouts[0].tabs[1].address.as_deref(),
            Some("https://example.test/")
        );
    }

    #[test]
    fn invalid_or_duplicate_object_ids_are_rejected() {
        let mut b = Book::default();
        for bad in [0, 1, 3] {
            b.layouts[0].tabs[0].id = bad;
            assert!(b.validate().is_err());
        }
        b.layouts[0].tabs[0].id = 2;
        b.layouts[0].tabs.push(SavedTab {
            id: 2,
            address: None,
        });
        assert!(b.validate().is_err());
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
