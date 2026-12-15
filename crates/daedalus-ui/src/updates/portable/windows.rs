use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
use std::path::Path;
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree},
    Security::{
        Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT},
        EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

pub(super) fn owned(path: &Path, meta: &std::fs::Metadata) -> bool {
    const REPARSE_POINT: u32 = 0x400;
    if meta.file_attributes() & REPARSE_POINT != 0 {
        return false;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut token = null_mut();
    let mut descriptor = null_mut();
    let mut owner = null_mut();
    let mut size = 0;
    // Pointer-aligned storage for TOKEN_USER and its variable-length SID.
    let mut storage = [0usize; 128];
    // SAFETY: the UTF-16 path is terminated, output pointers are writable and the
    // two SIDs remain backed by live storage until after the comparison.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let user = storage.as_mut_ptr().cast::<TOKEN_USER>();
        let ok = GetTokenInformation(
            token,
            TokenUser,
            user.cast(),
            size_of_val(&storage) as u32,
            &mut size,
        );
        CloseHandle(token);
        if ok == 0
            || GetNamedSecurityInfoW(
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
        let result = !owner.is_null() && EqualSid((*user).User.Sid, owner) != 0;
        LocalFree(descriptor);
        result
    }
}
