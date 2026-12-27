//! Only the fixed drive root is opened by absolute path. Every subsequent
//! lookup, creation, and publication uses a single name and a live parent.
use super::machine_file::denied;
use daedalus_proto::ProtoError;
use std::{
    fs::{File, OpenOptions},
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::Arc,
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_CREATE, FILE_DIRECTORY_FILE, FILE_DISPOSITION_INFORMATION,
            FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION,
            FILE_SYNCHRONOUS_IO_NONALERT, FileDispositionInformation, FileRenameInformation,
            NtCreateFile, NtSetInformationFile,
        },
    },
    Win32::{
        Foundation::{
            CloseHandle, LocalFree, OBJ_DONT_REPARSE, STATUS_OBJECT_NAME_NOT_FOUND, UNICODE_STRING,
        },
        Security::{
            ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAce,
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetSecurityDescriptorControl,
            GetTokenInformation, InitializeAcl, InitializeSecurityDescriptor,
            OWNER_SECURITY_INFORMATION, PSID, SE_DACL_PROTECTED, SECURITY_DESCRIPTOR,
            SetSecurityDescriptorControl, SetSecurityDescriptorDacl, SetSecurityDescriptorOwner,
            TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ALL_ACCESS, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
            FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
            FILE_WRITE_DATA, FileIdInfo, GetDriveTypeW, GetFileInformationByHandle,
            GetFileInformationByHandleEx, GetFinalPathNameByHandleW, GetVolumeInformationByHandleW,
            READ_CONTROL, SYNCHRONIZE, VOLUME_NAME_GUID,
        },
        System::{
            IO::IO_STATUS_BLOCK,
            SystemServices::{
                ACCESS_ALLOWED_ACE_TYPE, FILE_PERSISTENT_ACLS, SECURITY_DESCRIPTOR_REVISION,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
            WindowsProgramming::DRIVE_FIXED,
        },
    },
};

pub(super) fn component(s: &str) -> bool {
    let stem = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !s.is_empty()
        && !s.ends_with(['.', ' '])
        && !s
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|~"#.contains(c))
        && s.encode_utf16().count() <= 255
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
        })
}

pub(super) fn valid(path: &Path) -> bool {
    path.to_str().is_some_and(|s| {
        s.len() <= 4096
            && s.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
            && s.get(1..3) == Some(":\\")
            && s[3..].split('\\').all(component)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Directory,
    Content,
    Executable,
}

// Keep the entire chain open without FILE_SHARE_DELETE so a checked ancestor
// cannot be moved out from under an upload.
#[derive(Clone)]
pub(super) struct Directory {
    ancestors: Vec<Arc<File>>,
    path: PathBuf,
}
impl Directory {
    fn handle(&self) -> &File {
        self.ancestors.last().expect("drive root")
    }
    fn open(path: &Path) -> Result<Self, ProtoError> {
        Self::open_directory(path, false)
    }

    fn open_directory(path: &Path, allow_root: bool) -> Result<Self, ProtoError> {
        let root_only = matches!(path.as_os_str().as_encoded_bytes(), [drive, b':', b'\\'] if drive.is_ascii_uppercase());
        if !(valid(path) || allow_root && root_only) {
            return Err(denied());
        }
        let root = &path.to_str().ok_or_else(denied)?[..3];
        let wide: Vec<_> = root.encode_utf16().chain([0]).collect();
        // SAFETY: wide is a terminated drive root.
        if unsafe { GetDriveTypeW(wide.as_ptr()) } != DRIVE_FIXED {
            return Err(denied());
        }
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_TRAVERSE | SYNCHRONIZE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(root)
            .map_err(|_| denied())?;
        check(&file, Path::new(root), Entry::Directory)?;
        // A grant can live on a different volume than its policy. Mount points
        // below this root are rejected during the component walk.
        let mut flags = 0;
        // SAFETY: the root handle is live and only the flags output is requested.
        if unsafe {
            GetVolumeInformationByHandleW(
                file.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                &mut flags,
                null_mut(),
                0,
            )
        } == 0
            || flags & FILE_PERSISTENT_ACLS == 0
        {
            return Err(denied());
        }
        // A volume GUID must resolve to the root itself. Reject mapped paths
        // and substituted directories, even if a drive letter looks local.
        let guid = final_name(&file, VOLUME_NAME_GUID)?;
        if !guid.starts_with(r"\\?\Volume{")
            || !guid.ends_with("}\\")
            || guid[4..].matches('\\').count() != 1
        {
            return Err(denied());
        }
        let mut dir = Self {
            ancestors: vec![Arc::new(file)],
            path: root.into(),
        };
        for part in path.strip_prefix(root).map_err(|_| denied())? {
            dir.descend(Path::new(part), false)?.ok_or_else(denied)?;
        }
        Ok(dir)
    }

    fn descend(&mut self, name: &Path, create: bool) -> Result<Option<()>, ProtoError> {
        let Some(file) = self.child(name, Entry::Directory, create)? else {
            return Ok(None);
        };
        self.path.push(name);
        self.ancestors.push(Arc::new(file));
        Ok(Some(()))
    }

    pub(super) fn create_parents(&self, missing: &Path) -> Result<Self, ProtoError> {
        let mut dir = self.clone();
        for part in missing {
            dir.descend(Path::new(part), true)?.ok_or_else(denied)?;
        }
        Ok(dir)
    }

    fn child(&self, name: &Path, entry: Entry, create: bool) -> Result<Option<File>, ProtoError> {
        let directory = entry == Entry::Directory;
        if !name.to_str().is_some_and(component) {
            return Err(denied());
        }
        let mut wide: Vec<_> = name.as_os_str().encode_wide().collect();
        let length = (wide.len() * 2) as u16;
        let unicode = UNICODE_STRING {
            Length: length,
            MaximumLength: length,
            Buffer: wide.as_mut_ptr(),
        };
        let access = if directory {
            FILE_TRAVERSE
        } else if create {
            FILE_WRITE_DATA
        } else {
            FILE_READ_DATA
        };
        let access = if create { access | DELETE } else { access };
        let share = if directory {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        } else if create {
            0
        } else {
            FILE_SHARE_READ
        };
        let kind = if directory {
            FILE_DIRECTORY_FILE
        } else {
            FILE_NON_DIRECTORY_FILE
        };
        let open = |security: *const SECURITY_DESCRIPTOR| {
            let attributes = OBJECT_ATTRIBUTES {
                Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
                RootDirectory: self.handle().as_raw_handle(),
                ObjectName: &unicode,
                Attributes: OBJ_DONT_REPARSE,
                SecurityDescriptor: security,
                ..Default::default()
            };
            let mut raw = null_mut();
            // SAFETY: the parent handle, optional descriptor and counted UTF-16
            // component live through this synchronous call. Both outputs are writable.
            let status = unsafe {
                NtCreateFile(
                    &mut raw,
                    access | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE,
                    &attributes,
                    &mut IO_STATUS_BLOCK::default(),
                    null(),
                    0,
                    share,
                    if create { FILE_CREATE } else { FILE_OPEN },
                    kind | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
                    null(),
                    0,
                )
            };
            if status == STATUS_OBJECT_NAME_NOT_FOUND && !create {
                return Ok(None);
            }
            if status < 0 || raw.is_null() {
                return Err(denied());
            }
            // SAFETY: the successful call transfers one owned file handle.
            let file = unsafe { File::from_raw_handle(raw) };
            let checked = check(&file, &self.path.join(name), entry);
            if !create {
                checked?;
                return Ok(Some(file));
            }
            // Validate what the filesystem actually persisted before allowing
            // any bytes to be written or descendants to be created.
            let verified = checked
                .and_then(|()| private(&file))
                .and_then(|()| {
                    if directory {
                        file_identity(&file).map(Some)
                    } else {
                        Ok(None)
                    }
                })
                .inspect_err(|_| delete_on_close(&file))?;
            if let Some(created) = verified {
                // DELETE access would block later grant rechecks that deny
                // delete sharing. Reopen through the pinned parent and require
                // the same private directory before continuing the walk.
                drop(file);
                let pinned = self
                    .child(name, Entry::Directory, false)?
                    .ok_or_else(denied)?;
                if file_identity(&pinned)? != created {
                    return Err(denied());
                }
                private(&pinned)?;
                return Ok(Some(pinned));
            }
            Ok(Some(file))
        };
        if create {
            with_private_descriptor(|descriptor| open(descriptor))
        } else {
            open(null())
        }
    }
}

fn final_name(file: &File, flags: u32) -> Result<String, ProtoError> {
    let mut buffer = vec![0u16; 8192];
    // SAFETY: live file and writable UTF-16 buffer of the supplied capacity.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            flags,
        )
    } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(denied());
    }
    String::from_utf16(&buffer[..len]).map_err(|_| denied())
}

fn check(file: &File, path: &Path, entry: Entry) -> Result<(), ProtoError> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: info is writable and the handle remains borrowed.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (entry == Entry::Content && info.nNumberOfLinks != 1)
        || final_name(file, 0)?.strip_prefix(r"\\?\") != path.to_str()
    {
        return Err(denied());
    }
    Ok(())
}

pub(super) fn identity(dir: &Directory) -> Result<(u64, [u8; 16]), ProtoError> {
    file_identity(dir.handle())
}

fn file_identity(file: &File) -> Result<(u64, [u8; 16]), ProtoError> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the buffer layout and size match FileIdInfo.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(denied());
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

pub(super) fn resolve(root: &Path, parent: &Path) -> Result<(Directory, PathBuf), ProtoError> {
    let mut dir = Directory::open(root)?;
    let mut parts = parent
        .strip_prefix(root)
        .map_err(|_| denied())?
        .components();
    while let Some(part) = parts.next() {
        if dir.descend(Path::new(part.as_os_str()), false)?.is_none() {
            return Ok((dir, Path::new(part.as_os_str()).join(parts.as_path())));
        }
    }
    Ok((dir, PathBuf::new()))
}

pub(super) fn open_content(dir: &Directory, name: &Path) -> Result<File, ProtoError> {
    dir.child(name, Entry::Content, false)?.ok_or_else(denied)
}

pub(super) type CommandPaths = (Directory, File, Directory);

/// Pin the paths passed to CreateProcess. System binaries may have hard
/// links, but every component must still be local and free of reparse points.
pub(super) fn command_paths(program: &Path, cwd: &Path) -> Result<CommandPaths, ProtoError> {
    if !valid(program) {
        return Err(denied());
    }
    let parent = Directory::open_directory(program.parent().ok_or_else(denied)?, true)?;
    let name = Path::new(program.file_name().ok_or_else(denied)?);
    let executable = parent
        .child(name, Entry::Executable, false)?
        .ok_or_else(denied)?;
    Ok((parent, executable, Directory::open_directory(cwd, true)?))
}

fn with_user<T>(f: impl FnOnce(PSID) -> Result<T, ProtoError>) -> Result<T, ProtoError> {
    let mut storage = [0usize; 128];
    let mut token = null_mut();
    let mut size = 0;
    // SAFETY: the aligned token buffer holds TOKEN_USER and its SID for the
    // duration of the callback. The process token is closed once on success.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(denied());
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
        if ok == 0 {
            return Err(denied());
        }
        f((*user).User.Sid)
    }
}

// Apply an explicit protected DACL at creation, before bytes become visible.
fn with_private_descriptor<T>(
    f: impl FnOnce(&SECURITY_DESCRIPTOR) -> Result<T, ProtoError>,
) -> Result<T, ProtoError> {
    with_user(|user| {
        let mut storage = [0u32; 64];
        let acl = storage.as_mut_ptr().cast::<ACL>();
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        let raw = (&raw mut descriptor).cast();
        // SAFETY: ACL storage is DWORD-aligned. The user SID and absolute
        // descriptor, including all referenced storage, live until f returns.
        unsafe {
            if InitializeAcl(acl, size_of_val(&storage) as u32, ACL_REVISION) == 0
                || AddAccessAllowedAce(acl, ACL_REVISION, FILE_ALL_ACCESS, user) == 0
                || InitializeSecurityDescriptor(raw, SECURITY_DESCRIPTOR_REVISION) == 0
                || SetSecurityDescriptorOwner(raw, user, 0) == 0
                || SetSecurityDescriptorDacl(raw, 1, acl, 0) == 0
                || SetSecurityDescriptorControl(raw, SE_DACL_PROTECTED, SE_DACL_PROTECTED) == 0
            {
                return Err(denied());
            }
        }
        f(&descriptor)
    })
}

fn private(file: &File) -> Result<(), ProtoError> {
    with_user(|user| {
        let mut descriptor = null_mut();
        let mut owner = null_mut();
        let mut acl = null_mut();
        let mut ace = null_mut();
        let mut control = 0;
        let mut revision = 0;
        // SAFETY: GetSecurityInfo returns OS-validated owner and ACL pointers
        // backed by descriptor until LocalFree. Read the SID only for an
        // ACCESS_ALLOWED_ACE, whose SidStart is the first DWORD of its SID.
        unsafe {
            if GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            ) != 0
            {
                return Err(denied());
            }
            let allowed = !owner.is_null()
                && EqualSid(owner, user) != 0
                && !acl.is_null()
                && GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) != 0
                && control & SE_DACL_PROTECTED != 0
                && (*acl).AceCount == 1
                && GetAce(acl, 0, &mut ace) != 0
                && {
                    let entry = ace.cast::<ACCESS_ALLOWED_ACE>();
                    (*entry).Header.AceType as u32 == ACCESS_ALLOWED_ACE_TYPE
                        && EqualSid((&raw mut (*entry).SidStart).cast(), user) != 0
                };
            LocalFree(descriptor);
            allowed.then_some(()).ok_or_else(denied)
        }
    })
}

pub(super) fn policy(state: &Path, suffix: &str) -> Option<File> {
    if !valid(state) {
        return None;
    }
    let dir = Directory::open(state.parent()?).ok()?;
    private(dir.handle()).ok()?;
    let mut name = state.file_name()?.to_owned();
    name.push(suffix);
    let file = open_content(&dir, Path::new(&name)).ok()?;
    private(&file).ok()?;
    Some(file)
}

pub(super) struct Temporary<'a> {
    dir: &'a Directory,
    pub(super) file: File,
    published: bool,
}
impl<'a> Temporary<'a> {
    pub(super) fn new(dir: &'a Directory) -> Result<Self, ProtoError> {
        let name = format!(".daedalus-{}", uuid::Uuid::new_v4());
        let file = dir
            .child(Path::new(&name), Entry::Content, true)?
            .ok_or_else(denied)?;
        Ok(Self {
            dir,
            file,
            published: false,
        })
    }

    pub(super) fn publish(mut self, name: &Path, replace: bool) -> Result<(), ProtoError> {
        if !name.to_str().is_some_and(component) {
            return Err(denied());
        }
        let wide: Vec<_> = name.as_os_str().encode_wide().collect();
        let offset = std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName);
        let bytes = wide.len() * 2;
        let size = (offset + bytes).max(size_of::<FILE_RENAME_INFORMATION>());
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
        // SAFETY: pointer-aligned storage covers the header and the full
        // flexible UTF-16 tail. Both handles stay live through the rename.
        let status = unsafe {
            (*info).Anonymous.ReplaceIfExists = u8::from(replace);
            (*info).RootDirectory = self.dir.handle().as_raw_handle();
            (*info).FileNameLength = bytes as u32;
            info.cast::<u8>()
                .add(offset)
                .copy_from_nonoverlapping(wide.as_ptr().cast(), bytes);
            NtSetInformationFile(
                self.file.as_raw_handle(),
                &mut IO_STATUS_BLOCK::default(),
                info.cast(),
                size as u32,
                FileRenameInformation,
            )
        };
        if status < 0 {
            return Err(denied());
        }
        self.published = true;
        Ok(())
    }
}

impl Drop for Temporary<'_> {
    fn drop(&mut self) {
        if !self.published {
            delete_on_close(&self.file);
        }
    }
}

fn delete_on_close(file: &File) {
    let disposition = FILE_DISPOSITION_INFORMATION { DeleteFile: 1 };
    // SAFETY: this live handle was opened with DELETE for a new object.
    unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut IO_STATUS_BLOCK::default(),
            (&raw const disposition).cast(),
            size_of_val(&disposition) as u32,
            FileDispositionInformation,
        );
    }
}

#[cfg(test)]
pub(super) fn assert_private(path: &Path) {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .unwrap();
    private(&file).unwrap();
}

#[test]
fn owner_file_platform_failed_creation_checks_clean_up_by_handle() {
    let temp = tempfile::tempdir().unwrap();
    let path = daedalus_proto::strip_windows_verbatim_prefix(temp.path().canonicalize().unwrap());
    let mut directory = Directory::open(&path).unwrap();
    // Force final-name validation to fail after the handle-relative creation.
    directory.path.push("mismatch");
    assert!(Temporary::new(&directory).is_err());
    assert!(directory.create_parents(Path::new("parent")).is_err());
    assert_eq!(std::fs::read_dir(path).unwrap().count(), 0);
}

#[cfg(test)]
pub(super) fn protect_fixture(path: &Path) {
    use windows_sys::Win32::{
        Security::{Authorization::SetSecurityInfo, PROTECTED_DACL_SECURITY_INFORMATION},
        Storage::FileSystem::{WRITE_DAC, WRITE_OWNER},
    };
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | WRITE_OWNER)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .unwrap();
    with_private_descriptor(|descriptor| {
        // SAFETY: the test object and descriptor storage are both live.
        let status = unsafe {
            SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION
                    | DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION,
                descriptor.Owner,
                null_mut(),
                descriptor.Dacl,
                null(),
            )
        };
        assert_eq!(status, 0);
        Ok(())
    })
    .unwrap();
}

/// Resolve every component without following aliases, then compare the
/// resulting directory with the OS handle held by the live pane.
pub(crate) fn verified_directory(held: &File, path: &Path) -> Result<(), ProtoError> {
    let dir = Directory::open(path)?;
    // The full path was walked without following any reparse points. Compare
    // volume-qualified names while that entire chain remains pinned.
    let pinned = dir.handle();
    if final_name(held, VOLUME_NAME_GUID)? != final_name(pinned, VOLUME_NAME_GUID)? {
        return Err(denied());
    }
    // A cwd handle can grant traversal only. FileInternalInformation can
    // identify that object directly without reopening it for attributes.
    // The 64-bit index is a unique file ID on NTFS only.
    let mut system = [0u16; 32];
    // SAFETY: pinned stays open, the filesystem name buffer has the given
    // capacity, and all unused optional outputs are null.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            pinned.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            system.as_mut_ptr(),
            system.len() as u32,
        )
    };
    if ok == 0
        || !system
            .iter()
            .copied()
            .take_while(|c| *c != 0)
            .eq("NTFS".encode_utf16())
    {
        return Err(denied());
    }
    if ntfs_index(held)? != ntfs_index(pinned)? {
        return Err(denied());
    }
    Ok(())
}

fn ntfs_index(file: &File) -> Result<i64, ProtoError> {
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_INTERNAL_INFORMATION, FileInternalInformation, NtQueryInformationFile,
    };
    let mut io = IO_STATUS_BLOCK::default();
    let mut info = FILE_INTERNAL_INFORMATION::default();
    let len = size_of::<FILE_INTERNAL_INFORMATION>();
    // SAFETY: both output buffers remain live for the synchronous query.
    // The information class, output layout and size agree.
    let status = unsafe {
        NtQueryInformationFile(
            file.as_raw_handle(),
            &mut io,
            (&raw mut info).cast(),
            len as u32,
            FileInternalInformation,
        )
    };
    if status != 0 || io.Information != len || info.IndexNumber == 0 {
        return Err(denied());
    }
    Ok(info.IndexNumber)
}

#[test]
fn granted_file_transaction_windows_pane_traverse_only_handle() {
    let temp = tempfile::tempdir().unwrap();
    let path = daedalus_proto::strip_windows_verbatim_prefix(temp.path().canonicalize().unwrap());
    let other = path.join("other");
    std::fs::create_dir(&other).unwrap();
    let held = OpenOptions::new()
        .access_mode(FILE_TRAVERSE | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)
        .unwrap();
    let pinned = Directory::open(&path).unwrap();
    assert!(
        final_name(&held, VOLUME_NAME_GUID).unwrap()
            == final_name(pinned.handle(), VOLUME_NAME_GUID).unwrap()
    );
    assert_eq!(
        ntfs_index(&held).unwrap(),
        ntfs_index(pinned.handle()).unwrap()
    );
    verified_directory(&held, &path).unwrap();
    assert!(verified_directory(&held, &other).is_err());
}
