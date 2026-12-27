#[cfg(target_os = "linux")]
pub(crate) fn process_directory(pid: u32) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let link = format!("/proc/{pid}/cwd");
    let directory = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_PATH | nix::libc::O_DIRECTORY)
        .open(&link)
        .ok()?;
    let held = directory.metadata().ok()?;
    let path = std::fs::read_link(link).ok()?;
    // Linux appends " (deleted)" to an unlinked cwd. A real sibling
    // may have that exact name. Check identity against the pinned cwd.
    let named = std::fs::metadata(&path).ok()?;
    (held.dev() == named.dev() && held.ino() == named.ino()).then_some(path)
}

#[cfg(target_os = "macos")]
pub(crate) fn process_directory(pid: u32) -> Option<std::path::PathBuf> {
    use nix::libc;
    use std::os::unix::ffi::OsStringExt;
    let mut buffer = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = i32::try_from(std::mem::size_of::<libc::proc_vnodepathinfo>()).ok()?;
    // SAFETY: proc_pidinfo gets a writable buffer of the requested type and exact size.
    let bytes = unsafe {
        libc::proc_pidinfo(
            pid.try_into().ok()?,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            buffer.as_mut_ptr().cast(),
            size,
        )
    };
    if bytes != size {
        return None;
    }
    // SAFETY: the initialized structure is entirely numeric, with a fixed-size path array.
    let path = unsafe { buffer.assume_init() }.pvi_cdir.vip_path;
    let bytes: Vec<u8> = path.into_iter().flatten().map(|b| b as u8).collect();
    let end = bytes.iter().position(|&b| b == 0)?;
    Some(std::ffi::OsString::from_vec(bytes[..end].to_vec()).into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn process_directory(_: u32) -> Option<std::path::PathBuf> {
    None
}
