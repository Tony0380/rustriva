//! Use the desktop shell to select a user-approved download without running it.

use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use webview2_com::CoTaskMemPWSTR;
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, HWND},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::Shell::{
            AttachmentServices, FOLDERID_Downloads, IAttachmentExecute, KNOWN_FOLDER_FLAG,
            SHGetKnownFolderPath, SHOpenFolderAndSelectItems, SHParseDisplayName,
        },
    },
    core::{PCWSTR, Result},
};

/// Create a new staging directory on local NTFS with a protected ACL. Keep
/// the returned handle until after publishing to prevent renaming the folder.
/// The caller owns removing the empty directory after releasing the handle.
pub fn create_private_staging_dir(path: &Path) -> std::io::Result<std::fs::File> {
    staging::create(path)
}

#[allow(unsafe_code)]
mod staging {
    use std::{
        fs::{File, OpenOptions},
        io,
        os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
        path::{Component, Path, Prefix},
    };
    use windows::{
        Win32::{
            Foundation::{HANDLE, HLOCAL, LocalFree},
            Security::{
                Authorization::{
                    ConvertSecurityDescriptorToStringSecurityDescriptorW,
                    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
                    SDDL_REVISION_1, SE_FILE_OBJECT,
                },
                DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
            },
            Storage::FileSystem::{
                CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
                FILE_SHARE_WRITE, GetDriveTypeW, GetVolumeInformationByHandleW, GetVolumePathNameW,
                READ_CONTROL,
            },
            System::WindowsProgramming::DRIVE_FIXED,
        },
        core::{PCWSTR, PWSTR, w},
    };

    // OI/CI let the protection apply to the temporary file. OW is Owner
    // Rights, so inherited ACEs from the chosen folder cannot grant access.
    const ACL: &str = "(A;OICI;FA;;;SY)(A;OICI;FA;;;OW)";

    pub(super) fn create(path: &Path) -> io::Result<File> {
        let parent = path.parent().ok_or_else(unsupported)?;
        if !matches!(parent.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            || !path.is_absolute()
        {
            return Err(unsupported());
        }
        let parent = wide(parent)?;
        let mut volume = [0; 1024];
        // SAFETY: parent is NUL terminated, volume is writable and the
        // following API receives the root string just written into volume.
        unsafe {
            GetVolumePathNameW(PCWSTR(parent.as_ptr()), &mut volume)?;
            if GetDriveTypeW(PCWSTR(volume.as_ptr())) != DRIVE_FIXED {
                return Err(unsupported());
            }
        }

        let wide_path = wide(path)?;
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: The constant is valid SDDL. On success the system-allocated
        // self-relative descriptor remains owned until CreateDirectoryW returns.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;OW)"),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )?;
            let owned = LocalAllocation(descriptor.0);
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: owned.0,
                ..Default::default()
            };
            CreateDirectoryW(PCWSTR(wide_path.as_ptr()), Some(&attributes))?;
        }
        let result = verify(path);
        if result.is_err() {
            let _ = std::fs::remove_dir(path);
        }
        result
    }

    fn verify(path: &Path) -> io::Result<File> {
        use std::os::windows::fs::MetadataExt;

        let directory = OpenOptions::new()
            .access_mode((READ_CONTROL | FILE_READ_ATTRIBUTES).0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(path)?;
        let metadata = directory.metadata()?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(unsupported());
        }

        let handle = HANDLE(directory.as_raw_handle());
        let mut filesystem = [0; 32];
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let mut sddl = PWSTR::null();
        // SAFETY: The handle stays open throughout these calls. Each local
        // allocation returned by Windows is released after its last use.
        unsafe {
            GetVolumeInformationByHandleW(handle, None, None, None, None, Some(&mut filesystem))?;
            if !filesystem.starts_with(w!("NTFS").as_wide()) || filesystem[4] != 0 {
                return Err(unsupported());
            }
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                None,
                None,
                Some(&mut descriptor),
            )
            .ok()?;
            let _owned_descriptor = LocalAllocation(descriptor.0);
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut sddl,
                None,
            )?;
            let _owned_sddl = LocalAllocation(sddl.0.cast());
            let rendered = sddl.to_string().map_err(io::Error::other)?;
            if rendered
                .strip_prefix("D:P")
                .map(|rest| rest.strip_prefix("AI").unwrap_or(rest))
                != Some(ACL)
            {
                return Err(unsupported());
            }
        }
        Ok(directory)
    }

    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut path: Vec<u16> = path.as_os_str().encode_wide().collect();
        if path.contains(&0) {
            return Err(unsupported());
        }
        path.push(0);
        Ok(path)
    }

    fn unsupported() -> io::Error {
        io::Error::other("Could not verify a private staging directory on local NTFS")
    }

    struct LocalAllocation(*mut std::ffi::c_void);

    impl Drop for LocalAllocation {
        fn drop(&mut self) {
            // SAFETY: This owns an allocation returned by the Win32 APIs above.
            unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }
}

/// Call from the already initialized WebView UI apartment.
#[allow(unsafe_code)]
pub fn directory() -> Result<PathBuf> {
    // SAFETY: Downloads is a known folder for the current desktop user. The
    // shell returns a task-allocator-owned NUL-terminated string.
    unsafe {
        let output = SHGetKnownFolderPath(&FOLDERID_Downloads, KNOWN_FOLDER_FLAG(0), None)?;
        let owned = CoTaskMemPWSTR::from(output);
        Ok(PathBuf::from(OsString::from_wide(
            owned.as_ref().as_pcwstr().as_wide(),
        )))
    }
}

/// Hand a specifically confirmed Internet download to Windows Attachment Services.
/// The caller checks the file and source and keeps their Internet Zone metadata.
#[allow(unsafe_code)]
pub fn open_attachment(path: &Path, source: &str, window: isize) -> Result<()> {
    let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
    let mut from: Vec<u16> = source.encode_utf16().collect();
    if !path.is_absolute() || name.contains(&0) || from.contains(&0) || window == 0 {
        return Err(E_INVALIDARG.into());
    }
    name.push(0);
    from.push(0);
    // SAFETY: Call on the live window's COM UI apartment. The input strings
    // remain valid through the calls. Windows owns policy and trust prompts.
    unsafe {
        let attachment: IAttachmentExecute =
            CoCreateInstance(&AttachmentServices, None, CLSCTX_INPROC_SERVER)?;
        attachment.SetLocalPath(PCWSTR(name.as_ptr()))?;
        attachment.SetSource(PCWSTR(from.as_ptr()))?;
        attachment.CheckPolicy()?;
        attachment.Execute(HWND(window as *mut _), PCWSTR::null(), None)
    }
}

/// Select the supplied absolute file on the UI apartment without executing it.
#[allow(unsafe_code)]
pub fn reveal(path: &Path) -> Result<()> {
    let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
    if !path.is_absolute() || name.contains(&0) {
        return Err(E_INVALIDARG.into());
    }
    name.push(0);
    // SAFETY: The input string stays valid through parsing. The returned
    // absolute item ID is owned by this call and freed after the shell uses it.
    unsafe {
        let mut item = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut item, 0, None)?;
        let result = SHOpenFolderAndSelectItems(item, None, 0);
        CoTaskMemFree(Some(item.cast()));
        result
    }
}
