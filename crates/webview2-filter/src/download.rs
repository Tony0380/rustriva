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
