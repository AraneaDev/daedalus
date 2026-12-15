use std::io;
use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
use std::path::Path;
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree},
    Security::{
        Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT, SetNamedSecurityInfoW},
        EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

const REPARSE_POINT: u32 = 0x400;

fn with_user_sid<T>(f: impl FnOnce(PSID) -> io::Result<T>) -> io::Result<T> {
    let mut token = null_mut();
    let mut size = 0;
    // Pointer-aligned storage for TOKEN_USER and its variable-length SID.
    let mut storage = [0usize; 128];
    // SAFETY: the token handle is valid on success, user points into writable
    // storage and the SID remains backed by that storage throughout the call.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let user = storage.as_mut_ptr().cast::<TOKEN_USER>();
        let ok = GetTokenInformation(
            token,
            TokenUser,
            user.cast(),
            size_of_val(&storage) as u32,
            &mut size,
        );
        let error = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(error);
        }
        f((*user).User.Sid)
    }
}

pub(super) fn owned(path: &Path, meta: &std::fs::Metadata) -> bool {
    if meta.file_attributes() & REPARSE_POINT != 0 {
        return false;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut descriptor = null_mut();
    let mut owner = null_mut();
    // SAFETY: the UTF-16 path is terminated, output pointers are writable and the
    // two SIDs remain backed by live storage until after the comparison.
    unsafe {
        if GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        ) != 0
        {
            return false;
        }
        let result = !owner.is_null()
            && with_user_sid(|user| Ok(EqualSid(user, owner) != 0)).unwrap_or(false);
        LocalFree(descriptor);
        result
    }
}

// An elevated process can create Administrators-owned objects by default.
// Only normalize newly created files or test fixtures, never an existing install.
pub(in crate::updates) fn set_new_owner(path: &Path) -> io::Result<()> {
    let meta = path.symlink_metadata()?;
    if meta.file_attributes() & REPARSE_POINT != 0 {
        return Err(io::Error::other(
            "Refusing to set ownership on a reparse point",
        ));
    }
    if owned(path, &meta) {
        return Ok(());
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    with_user_sid(|user| {
        // SAFETY: the path is terminated, the SID is live and no ACL changes are requested.
        let error = unsafe {
            SetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                user,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if error == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(error as i32))
        }
    })
}
