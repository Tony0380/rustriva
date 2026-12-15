//! Explicit daily choices beside a regular profile's desktop graph.

use super::{StoreError, WriterLock, recovery_error};
use StoreError::*;
use rusqlite::{Connection, OpenFlags, params};
use std::{
    fs::{self, File, Metadata, TryLockError},
    io::{self, ErrorKind, Read},
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempPath;

const DB: &str = "daily-preferences.sqlite";
const LOCK: &str = "daily-preferences.lock";
const PENDING: &str = "daily-preferences-v1.pending.sqlite";
const APPLICATION_ID: i32 = 0x52564450;
const VERSION: i32 = 1;
const MAX_REVISION: u64 = i64::MAX as u64;
const SCHEMA: &str = "CREATE TABLE preferences (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    profile BLOB NOT NULL CHECK (length(profile)=16),
    revision INTEGER NOT NULL CHECK (revision>0),
    startup INTEGER NOT NULL CHECK (startup IN (0,1)),
    zoom INTEGER NOT NULL CHECK (zoom IN (80,90,100,110,125,150)),
    contrast INTEGER NOT NULL CHECK (contrast IN (0,1)),
    search INTEGER NOT NULL CHECK (search IN (0,1,2)),
    completed INTEGER NOT NULL CHECK (completed IN (0,1))
) STRICT";

type Result<T> = std::result::Result<T, StoreError>;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Startup {
    #[default]
    Restore,
    NewTab,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Search {
    #[default]
    Off,
    DuckDuckGo,
    Bing,
}

/// Saved choices for one regular profile. Revision zero is the virtual default.
/// When saving, `revision` must be the exact revision previously loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyPreferences {
    pub startup: Startup,
    pub zoom: u16,
    pub contrast: bool,
    pub search: Search,
    pub completed: bool,
    pub revision: u64,
}

impl Default for DailyPreferences {
    fn default() -> Self {
        Self {
            startup: Startup::Restore,
            zoom: 100,
            contrast: false,
            search: Search::Off,
            completed: false,
            revision: 0,
        }
    }
}

impl DailyPreferences {
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.zoom, 80 | 90 | 100 | 110 | 125 | 150) || self.revision > MAX_REVISION {
            return Err(InvalidChange);
        }
        Ok(())
    }

    /// Read the committed snapshot. `base` is the regular profile directory
    /// containing the desktop graph directory. Missing state is revision zero.
    pub fn load(base: impl AsRef<Path>, profile: u128) -> Result<Self> {
        let Some(base) = directory(base.as_ref(), profile)? else {
            return Ok(Self::default());
        };
        read(&base.join(DB), profile).map(|state| state.unwrap_or_default())
    }

    /// Save only in response to an explicit choice for a writable regular
    /// profile. The caller supplies policy and must already have opened its
    /// profile. On `OutcomeUnknown`, reload and reconcile before retrying.
    pub fn save(&self, base: impl AsRef<Path>, profile: u128) -> Result<Self> {
        self.save_inner(
            base.as_ref(),
            profile,
            #[cfg(test)]
            None,
        )
    }

    fn save_inner(
        &self,
        base: &Path,
        profile: u128,
        #[cfg(test)] cut: Option<tests::Cut>,
    ) -> Result<Self> {
        self.validate()?;
        let base = directory(base, profile)?.ok_or(Unavailable)?;
        let db = base.join(DB);
        let lock = base.join(LOCK);
        // Avoid creating a lock when the initial revision is already stale
        // or the destination cannot be opened. Check again under the lock.
        if !regular_file(&lock)? {
            if let Some(state) = read(&db, profile)? {
                if !regular_file(&lock)? {
                    return Err(RecoveryRequired);
                }
                self.next(state.revision)?;
            } else {
                self.next(0)?;
            }
        }
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
            .map_err(io_error)?;
        file.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => ProfileInUse,
            TryLockError::Error(error) => io_error(error),
        })?;
        let _writer = WriterLock(file);

        let previous = read(&db, profile)?;
        let saved = self.next(previous.map_or(0, |state| state.revision))?;
        let pending = stage(&base.join(PENDING), profile, saved)?;
        #[cfg(test)]
        if cut == Some(tests::Cut::BeforePublish) {
            std::process::exit(tests::Cut::BeforePublish as i32);
        }
        let published = if previous.is_some() {
            pending.persist(&db)
        } else {
            pending.persist_noclobber(&db)
        };
        published.map_err(|error| io_error(error.error))?;
        #[cfg(unix)]
        File::open(&base)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| OutcomeUnknown)?;
        #[cfg(test)]
        if cut == Some(tests::Cut::AfterPublish) {
            std::process::exit(tests::Cut::AfterPublish as i32);
        }
        if read(&db, profile) != Ok(Some(saved)) {
            return Err(OutcomeUnknown);
        }
        Ok(saved)
    }

    fn next(&self, current: u64) -> Result<Self> {
        if self.revision != current {
            return Err(Conflict(current));
        }
        if current == MAX_REVISION {
            return Err(RevisionExhausted);
        }
        Ok(Self {
            revision: current + 1,
            ..*self
        })
    }
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

fn directory(base: &Path, profile: u128) -> Result<Option<PathBuf>> {
    if profile == 0 || base.as_os_str().is_empty() {
        return Err(InvalidId);
    }
    match metadata(base)? {
        None => Ok(None),
        Some(info) if info.is_dir() && !is_link(&info) => {
            // SQLite NOFOLLOW checks the database path. On macOS, /var can
            // be a symlink ancestor of a real profile directory.
            #[cfg(unix)]
            let base = base.canonicalize().map_err(io_error)?;
            #[cfg(not(unix))]
            let base = base.to_owned();
            Ok(Some(base))
        }
        Some(_) => Err(RecoveryRequired),
    }
}

fn metadata(path: &Path) -> Result<Option<Metadata>> {
    match path.symlink_metadata() {
        Ok(info) => Ok(Some(info)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

fn regular_file(path: &Path) -> Result<bool> {
    match metadata(path)? {
        None => Ok(false),
        Some(info) if info.is_file() && !is_link(&info) => Ok(true),
        Some(_) => Err(RecoveryRequired),
    }
}

fn io_error(error: io::Error) -> StoreError {
    match error.kind() {
        ErrorKind::StorageFull => DiskFull,
        ErrorKind::AlreadyExists | ErrorKind::ResourceBusy => ProfileInUse,
        _ => Unavailable,
    }
}

fn open(path: &Path, access: OpenFlags) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        access | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch("PRAGMA trusted_schema = OFF;")?;
    Ok(db)
}

fn check_auxiliary_files(path: &Path) -> Result<()> {
    // Both staged and published snapshots are single files.
    for extension in ["sqlite-journal", "sqlite-wal", "sqlite-shm"] {
        if metadata(&path.with_extension(extension))?.is_some() {
            return Err(RecoveryRequired);
        }
    }
    Ok(())
}

fn read(path: &Path, profile: u128) -> Result<Option<DailyPreferences>> {
    check_auxiliary_files(path)?;
    if !regular_file(path)? {
        return Ok(None);
    }
    // File format versions 1/1 indicate classic journaling. Even a read-only
    // SQLite connection could create shared memory for a WAL database.
    let mut header = [0; 20];
    File::open(path)
        .map_err(io_error)?
        .read_exact(&mut header)
        .map_err(|error| match error.kind() {
            ErrorKind::UnexpectedEof => RecoveryRequired,
            _ => io_error(error),
        })?;
    if &header[..16] != b"SQLite format 3\0" || header[18..] != [1, 1] {
        return Err(RecoveryRequired);
    }
    let db = open(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA query_only = ON;")?;
    read_snapshot(&db, profile)
        .map(Some)
        .map_err(recovery_error)
}

fn read_snapshot(db: &Connection, profile: u128) -> Result<DailyPreferences> {
    let known: bool = db.query_row(
        "SELECT (SELECT application_id FROM pragma_application_id)=?1
            AND (SELECT user_version FROM pragma_user_version)=?2
            AND (SELECT count(*) FROM sqlite_schema)=1
            AND EXISTS (SELECT 1 FROM sqlite_schema WHERE name='preferences' AND sql=?3)",
        params![APPLICATION_ID, VERSION, SCHEMA],
        |row| row.get(0),
    )?;
    if !known || db.query_row("PRAGMA quick_check(1)", [], |row| row.get::<_, String>(0))? != "ok" {
        return Err(RecoveryRequired);
    }
    let (owner, revision, startup, zoom, contrast, search, completed) = db.query_row(
        "SELECT profile, revision, startup, zoom, contrast, search, completed
         FROM preferences WHERE singleton=1 AND revision>0
             AND contrast IN (0,1) AND completed IN (0,1)
             AND (SELECT count(*) FROM preferences)=1",
        [],
        |row| {
            Ok((
                row.get::<_, [u8; 16]>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, u16>(3)?,
                row.get::<_, bool>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, bool>(6)?,
            ))
        },
    )?;
    if owner != profile.to_be_bytes() {
        return Err(ProfileMismatch);
    }
    let startup = match startup {
        0 => Startup::Restore,
        1 => Startup::NewTab,
        _ => return Err(RecoveryRequired),
    };
    let search = match search {
        0 => Search::Off,
        1 => Search::DuckDuckGo,
        2 => Search::Bing,
        _ => return Err(RecoveryRequired),
    };
    let state = DailyPreferences {
        startup,
        zoom,
        contrast,
        search,
        completed,
        revision,
    };
    state.validate().map_err(|_| RecoveryRequired)?;
    Ok(state)
}

fn stage(path: &Path, profile: u128, saved: DailyPreferences) -> Result<TempPath> {
    // A previous process may have exited before publishing. The writer lock
    // covers this reserved staging name; its contents were never committed.
    check_auxiliary_files(path)?;
    if regular_file(path)? {
        fs::remove_file(path).map_err(io_error)?;
    }
    let file = File::create_new(path).map_err(io_error)?;
    let pending = TempPath::try_from_path(path).map_err(io_error)?;
    let mut db = open(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute_batch(
        "PRAGMA journal_mode = OFF; PRAGMA synchronous = EXTRA; PRAGMA fullfsync = ON;",
    )?;
    let tx = db.transaction()?;
    tx.pragma_update(None, "application_id", APPLICATION_ID)?;
    tx.pragma_update(None, "user_version", VERSION)?;
    tx.execute(SCHEMA, [])?;
    tx.execute(
        "INSERT INTO preferences VALUES (1,?1,?2,?3,?4,?5,?6,?7)",
        params![
            profile.to_be_bytes(),
            saved.revision,
            match saved.startup {
                Startup::Restore => 0,
                Startup::NewTab => 1,
            },
            saved.zoom,
            saved.contrast,
            match saved.search {
                Search::Off => 0,
                Search::DuckDuckGo => 1,
                Search::Bing => 2,
            },
            saved.completed,
        ],
    )?;
    tx.commit()?;
    if read_snapshot(&db, profile)? != saved {
        return Err(RecoveryRequired);
    }
    db.close().map_err(|(_, error)| StoreError::from(error))?;
    file.sync_all().map_err(io_error)?;
    Ok(pending)
}

#[cfg(test)]
mod tests;
