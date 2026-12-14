//! The native toolbar receives only counts, coarse errors and one-use handles.
//! Parsing, approval state and SQLite live on a serialized background worker.
use rustriva_edge_import::{ImportError, MAX_BYTES, Preview};
use rustriva_identity::local::{Action, LocalSession, Review};
use rustriva_transfer::{Counts, Destination, Error, Plan, Policy, Receipt};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    time::{Instant, SystemTime},
};

mod check;
pub use check::Measurements;

// This preview exposes exactly one regular profile. No agent or private
// context can construct the native bridge.
const PROFILE: u128 = 1;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    PreviewImport {},
    ImportHistory {},
    ApplyImport { token: String, duplicate: bool },
    UndoImport { token: String },
    CancelImport {},
}

pub enum Job {
    Request(Request),
    Files(Vec<PathBuf>),
    Fixture(u16),
}

fn bounded(path: &Path) -> Result<Vec<u8>> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("read");
    }
    let file = File::open(path).map_err(|_| "read")?;
    let mut buffer = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut buffer)
        .map_err(|_| "read")?;
    if buffer.len() > MAX_BYTES {
        return Err("large");
    }
    Ok(buffer)
}

fn inputs(paths: &[PathBuf]) -> Result<Inputs> {
    if !(1..=2).contains(&paths.len()) {
        return Err("selection");
    }
    let (mut favorites, mut session) = (None, None);
    for path in paths {
        let suffix = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let slot = match suffix.to_ascii_lowercase().as_str() {
            "html" | "htm" if favorites.is_none() => &mut favorites,
            "json" if session.is_none() => &mut session,
            _ => return Err("selection"),
        };
        *slot = Some(path);
    }
    Ok(Inputs {
        html: favorites.map(|p| bounded(p)).transpose()?,
        json: session.map(|p| bounded(p)).transpose()?,
    })
}

struct Inputs {
    html: Option<Vec<u8>>,
    json: Option<Vec<u8>>,
}

fn error(e: Error) -> &'static str {
    match e {
        Error::Input(e) => match e {
            ImportError::TooLarge => "large",
            ImportError::PreviewLimit => "limit",
            ImportError::InvalidFavorites => "favorites",
            ImportError::PrivateWindow => "private",
            ImportError::UnsafeAddress => "unsafe",
            ImportError::MissingInput => "selection",
            _ => "session",
        },
        Error::Expired | Error::Stale | Error::Confirmation | Error::CopyRequired => "stale",
        Error::Conflict { .. } => "conflict",
        Error::Policy => "policy",
        Error::DiskFull => "disk",
        Error::InUse => "busy",
        Error::Unavailable => "uncertain",
        Error::Invalid | Error::RecoveryRequired | Error::ProfileMismatch => "recovery",
    }
}

fn token() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "busy")?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

fn summary(c: Counts) -> Value {
    json!({"folders":c.folders,"favorites":c.favorites,"skipped":c.skipped_links,
        "windows":c.layouts,"tabs":c.tabs,"pinned":c.pinned,"groups":c.groups})
}

fn preview(p: Preview) -> Value {
    json!({"has_favorites":p.has_favorites,"has_session":p.has_session,
        "folders":p.folders,"favorites":p.favorites,"skipped":p.skipped_links,
        "windows":p.windows,"tabs":p.tabs,"pinned":p.pinned,"groups":p.groups,
        "labeled":p.labeled_windows,"ambiguous":p.ambiguous_windows})
}

struct Approval {
    token: String,
    plan: Plan,
    review: Review,
}
struct Undo {
    receipt: Receipt,
    revision: u64,
    review: Review,
    created: Instant,
    issued: SystemTime,
}
pub struct Flow {
    directory: PathBuf,
    owner: LocalSession,
    pending: Option<Approval>,
    reversals: HashMap<String, Undo>,
    pub measurements: Measurements,
}

impl Flow {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            owner: LocalSession::regular(PROFILE, Policy::default().epoch),
            pending: None,
            reversals: HashMap::new(),
            measurements: Measurements::default(),
        }
    }

    fn destination(&self) -> Result<Destination> {
        Destination::open(&self.directory, PROFILE).map_err(error)
    }

    fn reset(&mut self) {
        self.pending = None;
        self.reversals.clear();
        self.owner.revoke();
    }

    pub fn dispatch(&mut self, job: Job) -> Value {
        match self.execute(job) {
            Ok(view) => view,
            Err(code) => {
                self.reset();
                json!({"kind":"error","error":code})
            }
        }
    }

    fn execute(&mut self, job: Job) -> Result<Value> {
        match job {
            Job::Request(Request::ApplyImport { token, duplicate }) => {
                self.apply(&token, duplicate)
            }
            Job::Request(Request::UndoImport { token }) => self.undo(&token),
            Job::Request(Request::CancelImport {}) => {
                if self.pending.is_some() {
                    self.measurements.cancellations += 1;
                }
                self.reset();
                Ok(Value::Null)
            }
            Job::Request(Request::ImportHistory {}) => self.history(),
            Job::Request(Request::PreviewImport {}) => Err("selection"),
            Job::Files(paths) => self.prepare(inputs(&paths)?),
            Job::Fixture(port) => self.prepare(check::fixture(port)),
        }
    }

    fn prepare(&mut self, inputs: Inputs) -> Result<Value> {
        self.reset();
        let plan = Destination::preview_at(
            &self.directory,
            PROFILE,
            inputs.html.as_deref(),
            inputs.json.as_deref(),
            Policy::default(),
        )
        .map_err(error)?;
        let token = token()?;
        let view = json!({"kind":"preview","token":token,"summary":preview(plan.preview()),"duplicate":plan.duplicate()});
        let review = self.owner.review(Action::Apply(plan.fingerprint()));
        self.pending = Some(Approval {
            token,
            plan,
            review,
        });
        Ok(view)
    }

    fn apply(&mut self, handle: &str, duplicate: bool) -> Result<Value> {
        let Approval {
            token,
            plan,
            review,
        } = self.pending.take().ok_or("stale")?;
        if handle != token || duplicate != plan.duplicate() {
            return Err("stale");
        }
        let policy = Policy::default();
        let fingerprint = plan.fingerprint();
        self.owner
            .authorize(review, PROFILE, policy.epoch, Action::Apply(fingerprint))
            .map_err(|_| "policy")?;
        self.reset();
        let start = Instant::now();
        let receipt = self
            .destination()?
            .apply(&plan, fingerprint, duplicate, policy)
            .map_err(error)?;
        let apply = start.elapsed();
        self.owner.owns(receipt.profile).map_err(|_| "recovery")?;
        if receipt.undone_at.is_some() {
            return Err("stale");
        }
        let start = Instant::now();
        let reopened = self.destination().map_err(|_| "uncertain")?;
        reopened.verify(&plan).map_err(|_| "uncertain")?;
        let reopen = start.elapsed();
        let history = reopened.history().map_err(|_| "uncertain")?;
        if history.first() != Some(&receipt) {
            return Err("uncertain");
        }
        self.measurements.applied(receipt, apply, reopen);
        Ok(json!({"kind":"applied","summary":summary(receipt.counts),"number":history.len()}))
    }

    fn history(&mut self) -> Result<Value> {
        self.reset();
        let destination = self.destination()?;
        let revision = destination.status().map_err(error)?.revision;
        let receipts = destination.history().map_err(error)?;
        let mut batches = Vec::with_capacity(receipts.len());
        for (index, receipt) in receipts.iter().copied().enumerate() {
            self.owner.owns(receipt.profile).map_err(|_| "recovery")?;
            let undone = receipt.undone_at.is_some();
            let id = if undone {
                None
            } else {
                let handle = token()?;
                let review = self.owner.review(Action::Undo {
                    batch: receipt.batch,
                    revision,
                });
                self.reversals.insert(
                    handle.clone(),
                    Undo {
                        receipt,
                        revision,
                        review,
                        created: Instant::now(),
                        issued: SystemTime::now(),
                    },
                );
                Some(handle)
            };
            batches.push(json!({"token":id,"number":receipts.len()-index,"summary":summary(receipt.counts),"undone":undone}));
        }
        Ok(json!({"kind":"history","batches":batches}))
    }

    fn undo(&mut self, handle: &str) -> Result<Value> {
        let Undo {
            receipt,
            revision,
            review,
            created,
            issued,
        } = self.reversals.remove(handle).ok_or("stale")?;
        if created.elapsed().as_secs() >= 300
            || !issued.elapsed().is_ok_and(|age| age.as_secs() < 300)
        {
            return Err("stale");
        }
        let batch = receipt.batch;
        let mut destination = self.destination()?;
        if destination.status().map_err(error)?.revision != revision {
            return Err("stale");
        }
        let history = destination.history().map_err(error)?;
        let index = history
            .iter()
            .position(|row| *row == receipt)
            .ok_or("stale")?;
        self.owner.owns(receipt.profile).map_err(|_| "recovery")?;
        self.owner
            .authorize(
                review,
                PROFILE,
                Policy::default().epoch,
                Action::Undo { batch, revision },
            )
            .map_err(|_| "policy")?;
        self.reset();
        let start = Instant::now();
        let undone = destination.undo(batch, revision).map_err(error)?;
        let elapsed = start.elapsed();
        drop(destination);
        let reopened = self.destination().map_err(|_| "uncertain")?;
        if undone.undone_at.is_none()
            || reopened.read(batch).map_err(|_| "uncertain")?.is_some()
            || !reopened
                .history()
                .map_err(|_| "uncertain")?
                .contains(&undone)
        {
            return Err("uncertain");
        }
        self.measurements.undone(elapsed);
        Ok(json!({"kind":"undone","number":history.len()-index,"summary":summary(receipt.counts)}))
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub fn choose(window: &tao::window::Window, language: &str) -> Option<Vec<PathBuf>> {
    let title = if language == "it" {
        "Anteprima dei preferiti di Edge o di una sessione Rustriva"
    } else {
        "Preview Edge favorites or a Rustriva session"
    };
    rfd::FileDialog::new()
        .set_parent(window)
        .set_title(title)
        .add_filter("HTML / JSON", &["html", "htm", "json"])
        .pick_files()
}

#[cfg(test)]
mod tests;
