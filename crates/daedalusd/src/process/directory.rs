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

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn process_directory(_: u32) -> Option<std::path::PathBuf> {
    None
}

#[cfg(windows)]
pub(crate) use windows::process_directory;

#[cfg(windows)]
mod windows {
    use std::{
        fs::File,
        mem::{offset_of, size_of},
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        path::PathBuf,
        ptr::null_mut,
    };
    use windows_sys::{
        Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation},
        Win32::{
            Foundation::{DuplicateHandle, HANDLE, WAIT_TIMEOUT},
            Storage::FileSystem::{FILE_TRAVERSE, FILE_TYPE_DISK, GetFileType, SYNCHRONIZE},
            System::{
                Diagnostics::Debug::ReadProcessMemory,
                SystemInformation::{GetSystemDirectoryW, IMAGE_FILE_MACHINE_UNKNOWN},
                Threading::{
                    GetCurrentProcess, IsWow64Process2, OpenProcess, PEB,
                    PROCESS_BASIC_INFORMATION, PROCESS_DUP_HANDLE, PROCESS_QUERY_INFORMATION,
                    PROCESS_SYNCHRONIZE, PROCESS_VM_READ, QueryFullProcessImageNameW,
                    RTL_USER_PROCESS_PARAMETERS, WaitForSingleObject,
                },
            },
        },
    };

    fn native(machine: u16, system: u16) -> bool {
        use windows_sys::Win32::System::SystemInformation::{
            IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64,
        };
        machine == IMAGE_FILE_MACHINE_UNKNOWN
            && ((cfg!(target_arch = "x86_64") && system == IMAGE_FILE_MACHINE_AMD64)
                || (cfg!(target_arch = "aarch64") && system == IMAGE_FILE_MACHINE_ARM64))
    }

    fn supported(process: HANDLE) -> Option<()> {
        // PowerShell locations (including non-filesystem providers) can be
        // unrelated to the Win32 cwd. Only accept the native system cmd.exe.
        let (mut machine, mut system) = (0, 0);
        let mut dir = [0u16; 512];
        let mut image = [0u16; 512];
        let mut size = image.len() as u32;
        // SAFETY: the process stays open, and all outputs have the advertised capacity.
        let len = unsafe {
            if IsWow64Process2(process, &mut machine, &mut system) == 0
                || !native(machine, system)
                || QueryFullProcessImageNameW(process, 0, image.as_mut_ptr(), &mut size) == 0
            {
                return None;
            }
            GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) as usize
        };
        if len == 0 || len >= dir.len() {
            return None;
        }
        let trusted = String::from_utf16(&dir[..len]).ok()? + r"\cmd.exe";
        let image = String::from_utf16(image.get(..size as usize)?).ok()?;
        image.eq_ignore_ascii_case(&trusted).then_some(())
    }

    fn copy(process: HANDLE, address: usize, bytes: &mut [u8]) -> Option<()> {
        let mut read = 0;
        // SAFETY: only the OS interprets the remote address. The local buffer
        // contains bytes and is read only after a complete copy.
        let ok = unsafe {
            ReadProcessMemory(
                process,
                address as _,
                bytes.as_mut_ptr().cast(),
                bytes.len(),
                &mut read,
            )
        };
        (ok != 0 && read == bytes.len()).then_some(())
    }

    fn cwd(process: HANDLE, peb: usize) -> Option<(PathBuf, usize)> {
        let mut pointer = [0; size_of::<usize>()];
        copy(
            process,
            peb.checked_add(offset_of!(PEB, ProcessParameters))?,
            &mut pointer,
        )?;
        let params = usize::from_ne_bytes(pointer);
        // Native 64-bit RTL_USER_PROCESS_PARAMETERS stores CURDIR after
        // ConsoleHandle, ConsoleFlags and the three standard handles. The
        // public binding reserves these fields. Treat every value as untrusted.
        let offset = offset_of!(RTL_USER_PROCESS_PARAMETERS, Reserved2) + 5 * size_of::<usize>();
        let mut data = [0; 24];
        copy(process, params.checked_add(offset)?, &mut data)?;
        let len = usize::from(u16::from_le_bytes([data[0], data[1]]));
        let capacity = usize::from(u16::from_le_bytes([data[2], data[3]]));
        let buffer = usize::from_ne_bytes(data[8..16].try_into().ok()?);
        let handle = usize::from_ne_bytes(data[16..].try_into().ok()?);
        if !(6..=8192).contains(&len)
            || len > capacity
            || !len.is_multiple_of(2)
            // CURDIR may tag the low two bits. Reject flag-only values.
            || handle & !3 == 0
            || handle > i32::MAX as usize
        {
            return None;
        }
        #[cfg(test)]
        eprintln!("cwd: reading counted directory path");
        let mut bytes = vec![0; len];
        copy(process, buffer, &mut bytes)?;
        let wide: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        let path = String::from_utf16(&wide).ok()?;
        Some((
            PathBuf::from(path.strip_suffix('\\').unwrap_or(&path)),
            handle,
        ))
    }

    pub(crate) fn process_directory(pid: u32) -> Option<PathBuf> {
        // Test output is deliberately stage-only. Never log the sampled path.
        #[cfg(test)]
        eprintln!("cwd: opening process");
        let rights =
            PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE;
        // SAFETY: a successful OpenProcess returns one owned handle.
        let process = unsafe {
            let raw = OpenProcess(rights, 0, pid);
            if raw.is_null() {
                return None;
            }
            OwnedHandle::from_raw_handle(raw)
        };
        let raw = process.as_raw_handle();
        #[cfg(test)]
        eprintln!("cwd: checking architecture and shell");
        supported(raw)?;
        #[cfg(test)]
        eprintln!("cwd: querying process parameters");
        let mut info = PROCESS_BASIC_INFORMATION::default();
        let mut size = 0;
        let expected = size_of::<PROCESS_BASIC_INFORMATION>() as u32;
        // SAFETY: the output type and size match ProcessBasicInformation.
        let status = unsafe {
            NtQueryInformationProcess(
                raw,
                ProcessBasicInformation,
                (&raw mut info).cast(),
                expected,
                &mut size,
            )
        };
        if status != 0 || size != expected || info.PebBaseAddress.is_null() {
            return None;
        }
        let peb = info.PebBaseAddress as usize;
        #[cfg(test)]
        eprintln!("cwd: reading native directory record");
        let (path, handle) = cwd(raw, peb)?;
        let mut duplicate = null_mut();
        // A Win32 current directory can have traversal rights only. Duplicate
        // those rights and retain the original tags for the second sample.
        #[cfg(test)]
        eprintln!("cwd: duplicating directory handle");
        // SAFETY: the OS validates the untagged source handle. Own only the
        // new, non-inheritable duplicate, never the source.
        let file = unsafe {
            if DuplicateHandle(
                raw,
                (handle & !3) as HANDLE,
                GetCurrentProcess(),
                &mut duplicate,
                FILE_TRAVERSE | SYNCHRONIZE,
                0,
                0,
            ) == 0
            {
                return None;
            }
            let owned = OwnedHandle::from_raw_handle(duplicate);
            #[cfg(test)]
            eprintln!("cwd: checking handle type");
            if GetFileType(duplicate) != FILE_TYPE_DISK {
                return None;
            }
            File::from(owned)
        };
        crate::server::verified_directory(&file, &path).ok()?;
        #[cfg(test)]
        eprintln!("cwd: checking for child processes");
        // The root may be waiting on another shell with its own location.
        // A missing snapshot cannot prove that the root is alone.
        if crate::process::inventory::ProcessTree::capture()
            .ok()?
            .has_children(pid)
        {
            return None;
        }
        #[cfg(test)]
        eprintln!("cwd: checking second sample and process liveness");
        let (after, current) = cwd(raw, peb)?;
        // SAFETY: the process handle remains open through the nonblocking wait.
        (after.as_os_str() == path.as_os_str()
            && current == handle
            && unsafe { WaitForSingleObject(raw, 0) } == WAIT_TIMEOUT)
            .then_some(path)
    }

    #[test]
    fn granted_file_transaction_windows_pane_rejects_emulated_layouts() {
        use windows_sys::Win32::System::SystemInformation::{
            IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_I386,
        };
        assert!(!native(IMAGE_FILE_MACHINE_I386, IMAGE_FILE_MACHINE_AMD64));
        assert!(!native(IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64));
    }
}
