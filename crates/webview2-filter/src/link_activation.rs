//! Native transport for explicit same-user desktop activation.
#![allow(unsafe_code)]

use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    mem::size_of,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING,
            ERROR_PIPE_NOT_CONNECTED, HANDLE, HLOCAL, LocalFree,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
            SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
            FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FileIdInfo, GetDriveTypeW,
            GetFileInformationByHandleEx, PIPE_ACCESS_DUPLEX, READ_CONTROL,
            SECURITY_IDENTIFICATION, SYNCHRONIZE,
        },
        System::{
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_NOWAIT,
                PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE,
                PeekNamedPipe, SetNamedPipeHandleState,
            },
            SystemInformation::GetTickCount64,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
    core::{PCWSTR, PWSTR},
};

struct LocalAllocation(*mut c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: Each value comes from an API that transfers a LocalFree allocation.
        unsafe { LocalFree(Some(HLOCAL(self.0))) };
    }
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn sid_string(sid: PSID) -> io::Result<String> {
    let mut name = PWSTR::null();
    // SAFETY: Callers supply a SID from a live token or security descriptor.
    unsafe { ConvertSidToStringSidW(sid, &mut name) }.map_err(|_| denied())?;
    let _owned = LocalAllocation(name.0.cast());
    // SAFETY: The conversion provides a live NUL-terminated string.
    unsafe { name.to_string() }.map_err(|_| denied())
}

fn current_sid() -> io::Result<String> {
    let mut raw = HANDLE::default();
    // SAFETY: The current process pseudo-handle is valid and raw is writable.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) }
        .map_err(|_| denied())?;
    // SAFETY: Successful OpenProcessToken transfers a real closeable handle.
    let _token = unsafe { OwnedHandle::from_raw_handle(raw.0) };
    #[repr(C)]
    struct UserAndSid {
        user: TOKEN_USER,
        sid: [u8; 68], // SECURITY_MAX_SID_SIZE
    }
    let mut buffer = UserAndSid {
        user: TOKEN_USER::default(),
        sid: [0; 68],
    };
    let mut written = 0;
    // SAFETY: The buffer is aligned and large enough for TOKEN_USER and any SID.
    // A successful call sets the SID pointer into this buffer.
    unsafe {
        GetTokenInformation(
            raw,
            TokenUser,
            Some((&raw mut buffer).cast()),
            size_of::<UserAndSid>() as u32,
            &mut written,
        )
    }
    .map_err(|_| denied())?;
    sid_string(buffer.user.User.Sid)
}

fn open_local_lock(graph: &Path) -> io::Result<(File, File)> {
    let mut components = graph.components();
    let drive = match components.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
            _ => return Err(denied()),
        },
        _ => return Err(denied()),
    };
    if components.next() != Some(Component::RootDir) {
        return Err(denied());
    }
    let root = format!("{}:\\", char::from(drive));
    // SAFETY: The fixed-drive check receives a NUL-terminated drive root.
    if unsafe { GetDriveTypeW(PCWSTR(wide(&root).as_ptr())) } != 3 {
        return Err(denied());
    }
    let mut path = PathBuf::from(root);
    let mut ancestors = Vec::new();
    for component in components {
        let Component::Normal(name) = component else {
            return Err(denied());
        };
        // Refuse alternate data streams and names that are reinterpreted by Win32.
        let name = name.to_str().ok_or_else(denied)?;
        if name.contains(':') || name.ends_with(['.', ' ']) {
            return Err(denied());
        }
        path.push(name);
        ancestors.push(open_component(&path, true)?);
    }
    let graph = ancestors.pop().ok_or_else(denied)?;
    let lock = open_component(&path.join("profile.lock"), false)?;
    Ok((graph, lock))
}

fn open_component(path: &Path, directory: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        // Prevent replacement while resolving the fixed path. Read no lock contents.
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(path)?;
    let attributes = file.metadata()?;
    if attributes.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || directory && !attributes.is_dir()
        || !directory && !attributes.is_file()
    {
        return Err(denied());
    }
    Ok(file)
}

/// Windows derives the endpoint from a real profile lock and the current SID.
/// The caller must have established the writer state through the desktop store.
pub struct Endpoint {
    name: String,
    sid: String,
    _profile_lock: File,
}

fn file_id(file: &File) -> io::Result<(u64, u128)> {
    let mut identity = FILE_ID_INFO::default();
    // SAFETY: The metadata handle is live and identity has the layout of FILE_ID_INFO.
    unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            FileIdInfo,
            (&raw mut identity).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    }
    .map_err(|_| denied())?;
    let id = u128::from_be_bytes(identity.FileId.Identifier);
    if id == 0 {
        return Err(denied());
    }
    Ok((identity.VolumeSerialNumber, id))
}

impl Endpoint {
    pub fn from_graph(graph: &Path, profile: u8) -> io::Result<Self> {
        if !matches!(profile, 1 | 2) {
            return Err(denied());
        }
        let (graph, lock) = open_local_lock(graph)?;
        let (volume, directory_id) = file_id(&graph)?;
        let (lock_volume, lock_id) = file_id(&lock)?;
        if volume != lock_volume {
            return Err(denied());
        }
        let sid = current_sid()?;
        Ok(Self {
            name: format!(
                r"\\.\pipe\Rustriva.Activation.1.{sid}.{profile}.{volume:016x}.{directory_id:032x}.{lock_id:032x}"
            ),
            sid,
            _profile_lock: lock,
        })
    }

    pub fn listen(&self, capacity: u32) -> io::Result<Pipe> {
        let sddl = wide(&format!("O:{}D:P(A;;GRGW;;;{})", self.sid, self.sid));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: The string is terminated and the output is a writable pointer.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(|_| denied())?;
        let _owned = LocalAllocation(descriptor.0);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: The name and descriptor stay live for the duration of this call.
        let raw = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide(&self.name).as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_MESSAGE
                    | PIPE_READMODE_MESSAGE
                    | PIPE_NOWAIT
                    | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                capacity,
                capacity,
                0,
                Some(&attributes),
            )
        };
        if raw.is_invalid() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Successful creation transfers sole ownership of a closeable handle.
        Ok(Pipe(unsafe { File::from_raw_handle(raw.0) }))
    }

    pub fn connect(&self) -> io::Result<Option<Pipe>> {
        let file = match OpenOptions::new()
            .access_mode(
                (FILE_READ_DATA
                    | FILE_WRITE_DATA
                    | FILE_WRITE_ATTRIBUTES
                    | READ_CONTROL
                    | SYNCHRONIZE)
                    .0,
            )
            .security_qos_flags(SECURITY_IDENTIFICATION.0)
            .open(&self.name)
        {
            Ok(file) => file,
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    || error.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let mut owner = PSID::default();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: The handle is live and both output pointers are writable.
        let status = unsafe {
            GetSecurityInfo(
                handle(&file),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                None,
                None,
                Some(&mut descriptor),
            )
        };
        if status.is_err() {
            return Err(denied());
        }
        let _owned = LocalAllocation(descriptor.0);
        if owner.0.is_null() || sid_string(owner)? != self.sid {
            return Err(denied());
        }
        let mode = PIPE_READMODE_MESSAGE | PIPE_NOWAIT;
        // SAFETY: The handle is live and mode is initialized for this call.
        unsafe { SetNamedPipeHandleState(handle(&file), Some(&mode), None, None) }
            .map_err(|_| denied())?;
        Ok(Some(Pipe(file)))
    }
}

/// A pipe endpoint in nonblocking, message-read mode.
pub struct Pipe(File);

impl Pipe {
    pub fn accept(&self) -> io::Result<bool> {
        // SAFETY: The server handle is live, synchronous and nonblocking.
        match unsafe { ConnectNamedPipe(handle(&self.0), None) } {
            Ok(()) => Ok(false), // A disconnected instance is now listening again.
            Err(error) if error.code() == ERROR_PIPE_CONNECTED.to_hresult() => Ok(true),
            Err(error) if error.code() == ERROR_PIPE_LISTENING.to_hresult() => Ok(false),
            Err(error) if error.code() == ERROR_NO_DATA.to_hresult() => {
                self.disconnect()?;
                Ok(false)
            }
            Err(_) => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    pub fn disconnect(&self) -> io::Result<()> {
        // SAFETY: The handle remains live and this is only called on the server end.
        match unsafe { DisconnectNamedPipe(handle(&self.0)) } {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ERROR_PIPE_NOT_CONNECTED.to_hresult() => Ok(()),
            Err(_) => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    pub fn pending(&self) -> io::Result<u32> {
        let mut available = 0;
        // SAFETY: The handle and output pointer are live. No buffer is requested.
        unsafe { PeekNamedPipe(handle(&self.0), None, 0, None, Some(&mut available), None) }
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(available)
    }

    pub fn read(&self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
        if self.pending()? == 0 {
            return Ok(None);
        }
        match (&self.0).read(buffer) {
            Ok(0) => Err(io::ErrorKind::BrokenPipe.into()),
            Ok(length) => Ok(Some(length)),
            Err(error) if error.raw_os_error() == Some(ERROR_NO_DATA.0 as i32) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn write(&self, frame: &[u8]) -> io::Result<()> {
        if (&self.0).write(frame)? == frame.len() {
            Ok(())
        } else {
            Err(io::ErrorKind::WriteZero.into())
        }
    }
}

/// Shared monotonic clock for deadlines sent between two local processes.
pub fn tick() -> u64 {
    // SAFETY: The function has no arguments or preconditions.
    unsafe { GetTickCount64() }
}
