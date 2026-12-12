//! Platform-specific private storage and verification for `engine.adoption`.
//!
//! Unix keeps `0o600` owner-only permissions; macOS additionally strips
//! inheritable extended ACLs on create and refuses files or parent directories
//! with extended ACL entries granting access to other principals; Windows
//! creates the file with an explicit protected DACL (current user, SYSTEM,
//! Administrators) and verifies owner and DACL on the opened handle.

use std::io;
use std::path::Path;

#[allow(dead_code)]
#[cfg(unix)]
pub(crate) fn write_private_file(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "private record path has no parent directory",
        )
    })?;
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing to follow symlink for private record",
            ));
        }
    }
    let mut nonce = [0u8; 8];
    getrandom::fill(&mut nonce).map_err(|_| io::Error::other("random temp name failed"))?;
    let tmp_name = format!(
        ".engine.adoption.{}.{}.tmp",
        std::process::id(),
        nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let tmp_path = parent.join(tmp_name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp_path)?;
    let write_res = (|| -> io::Result<()> {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            macos::clear_fd_extended_acl(file.as_raw_fd())?;
        }
        file.write_all(data)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[allow(dead_code)]
#[cfg(windows)]
pub(crate) fn write_private_file(path: &Path, data: &[u8]) -> io::Result<()> {
    windows_impl::write_private_file(path, data)
}

#[allow(dead_code)]
#[cfg(not(any(unix, windows)))]
pub(crate) fn write_private_file(_path: &Path, _data: &[u8]) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "private record storage is unsupported on this platform",
    ))
}

#[allow(dead_code)]
pub(crate) fn read_private_file(path: &Path, max_bytes: u64) -> Option<String> {
    #[cfg(unix)]
    {
        use std::io::Read;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

        let euid = unsafe { libc::geteuid() };
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            let parent = path.parent()?;
            let dir = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(parent)
                .ok()?;
            if !macos::fd_has_no_granting_acl(dir.as_raw_fd(), euid) {
                return None;
            }
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > max_bytes {
            return None;
        }
        if meta.uid() != euid || (meta.permissions().mode() & 0o077) != 0 {
            return None;
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            if !macos::fd_has_no_granting_acl(file.as_raw_fd(), euid) {
                return None;
            }
        }
        let mut text = String::new();
        file.take(max_bytes).read_to_string(&mut text).ok()?;
        Some(text)
    }
    #[cfg(windows)]
    {
        windows_impl::read_private_file(path, max_bytes)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, max_bytes);
        None
    }
}

#[cfg(target_os = "macos")]
pub(crate) mod macos {
    use std::ffi::c_void;
    use std::io;

    const ACL_TYPE_EXTENDED: libc::c_int = 0x0000_0100;
    const ACL_FIRST_ENTRY: libc::c_int = 0;
    const ACL_NEXT_ENTRY: libc::c_int = -1;
    const ACL_EXTENDED_ALLOW: u32 = 1;
    const ACL_EXTENDED_DENY: u32 = 2;

    extern "C" {
        fn acl_get_fd_np(fd: libc::c_int, acl_type: libc::c_int) -> *mut c_void;
        fn acl_set_fd_np(fd: libc::c_int, acl: *mut c_void, acl_type: libc::c_int) -> libc::c_int;
        fn acl_init(count: libc::c_int) -> *mut c_void;
        fn acl_free(obj_p: *mut c_void) -> libc::c_int;
        fn acl_get_entry(
            acl: *mut c_void,
            entry_id: libc::c_int,
            entry_p: *mut *mut c_void,
        ) -> libc::c_int;
        fn acl_get_tag_type(entry_d: *mut c_void, tag_type_p: *mut u32) -> libc::c_int;
        fn acl_get_qualifier(entry_d: *mut c_void) -> *mut c_void;
        fn mbr_uid_to_uuid(id: libc::uid_t, uu: *mut u8) -> libc::c_int;
    }

    struct AclGuard(*mut c_void);
    impl Drop for AclGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    acl_free(self.0);
                }
            }
        }
    }

    /// Remove any extended ACL entries (inherited or explicit) from `fd`.
    #[allow(dead_code)]
    pub(crate) fn clear_fd_extended_acl(fd: libc::c_int) -> io::Result<()> {
        let empty = unsafe { acl_init(0) };
        if empty.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _guard = AclGuard(empty);
        if unsafe { acl_set_fd_np(fd, empty, ACL_TYPE_EXTENDED) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// True only when `fd` has no extended ACL entries granting access to any
    /// principal other than `euid`.
    #[allow(dead_code)]
    pub(crate) fn fd_has_no_granting_acl(fd: libc::c_int, euid: libc::uid_t) -> bool {
        let acl = unsafe { acl_get_fd_np(fd, ACL_TYPE_EXTENDED) };
        if acl.is_null() {
            return io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT);
        }
        let _guard = AclGuard(acl);
        let mut self_uuid = [0u8; 16];
        let have_self_uuid = unsafe { mbr_uid_to_uuid(euid, self_uuid.as_mut_ptr()) } == 0;

        let mut entry: *mut c_void = std::ptr::null_mut();
        let mut which = ACL_FIRST_ENTRY;
        while unsafe { acl_get_entry(acl, which, &mut entry) } == 0 {
            which = ACL_NEXT_ENTRY;
            if entry.is_null() {
                return false;
            }
            let mut tag = 0u32;
            if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
                return false;
            }
            match tag {
                ACL_EXTENDED_DENY => {}
                ACL_EXTENDED_ALLOW => {
                    if !have_self_uuid {
                        return false;
                    }
                    let qual = unsafe { acl_get_qualifier(entry) };
                    if qual.is_null() {
                        return false;
                    }
                    let entry_uuid = unsafe { std::ptr::read_unaligned(qual.cast::<[u8; 16]>()) };
                    unsafe {
                        acl_free(qual);
                    }
                    if entry_uuid != self_uuid {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

#[allow(dead_code)]
#[cfg(windows)]
pub(crate) mod windows_impl {
    use std::ffi::c_void;
    use std::io::{self, Read, Write};
    use std::mem::offset_of;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{
        GetLastError, ERROR_INSUFFICIENT_BUFFER, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::{
        AddAccessAllowedAceEx, CreateWellKnownSid, EqualSid, GetKernelObjectSecurity, GetLengthSid,
        GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
        GetSidLengthRequired, GetTokenInformation, InitializeAcl, InitializeSecurityDescriptor,
        IsValidSid, SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
        SetSecurityDescriptorOwner, TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_REVISION, DACL_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        SE_DACL_PROTECTED, SID, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER,
        WELL_KNOWN_SID_TYPE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, GetFileType, MoveFileExW,
        BY_HANDLE_FILE_INFORMATION, CREATE_NEW, FILE_ALL_ACCESS, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FILE_TYPE_DISK, MOVEFILE_REPLACE_EXISTING, OPEN_EXISTING, READ_CONTROL, SYNCHRONIZE,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE: u8 = 1;

    pub(crate) struct TokenSid {
        buf: Vec<u64>,
        extract: unsafe fn(*const u8) -> PSID,
    }

    impl TokenSid {
        fn user() -> io::Result<Self> {
            unsafe fn sid_from_user(ptr: *const u8) -> PSID {
                (*(ptr.cast::<TOKEN_USER>())).User.Sid
            }
            Self::query(TokenUser, size_of::<TOKEN_USER>(), sid_from_user)
        }

        fn query(
            class: TOKEN_INFORMATION_CLASS,
            min_bytes: usize,
            extract: unsafe fn(*const u8) -> PSID,
        ) -> io::Result<Self> {
            let mut token: HANDLE = null_mut();
            if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let token_guard = unsafe { OwnedHandle::from_raw_handle(token.cast()) };
            let mut needed = 0u32;
            unsafe {
                GetTokenInformation(
                    token_guard.as_raw_handle().cast(),
                    class,
                    null_mut(),
                    0,
                    &mut needed,
                );
            }
            let err = unsafe { GetLastError() };
            if err != ERROR_INSUFFICIENT_BUFFER && err != 0 {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            let words = (needed as usize).max(min_bytes).div_ceil(8);
            let mut buf = vec![0u64; words];
            if unsafe {
                GetTokenInformation(
                    token_guard.as_raw_handle().cast(),
                    class,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * 8) as u32,
                    &mut needed,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            let sid = unsafe { extract(buf.as_ptr().cast()) };
            if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid Windows token SID",
                ));
            }
            Ok(Self { buf, extract })
        }

        pub(crate) fn as_psid(&self) -> PSID {
            unsafe { (self.extract)(self.buf.as_ptr().cast()) }
        }
    }

    pub(crate) struct WellKnownSid {
        buf: [u64; 16],
    }

    impl WellKnownSid {
        fn new(kind: WELL_KNOWN_SID_TYPE) -> io::Result<Self> {
            let mut buf = [0u64; 16];
            let mut size = size_of_val(&buf) as u32;
            if unsafe { CreateWellKnownSid(kind, null_mut(), buf.as_mut_ptr().cast(), &mut size) }
                == 0
            {
                return Err(io::Error::last_os_error());
            }
            let sid = buf.as_mut_ptr().cast();
            if unsafe { IsValidSid(sid) } == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid well-known SID",
                ));
            }
            Ok(Self { buf })
        }

        pub(crate) fn as_psid(&self) -> PSID {
            self.buf.as_ptr().cast_mut().cast()
        }
    }

    unsafe fn bounded_aces(acl: *const ACL, room: usize) -> Option<Vec<*mut c_void>> {
        let align = size_of::<u32>();
        if acl.is_null() || !(acl as usize).is_multiple_of(align) || room < size_of::<ACL>() {
            return None;
        }
        let header = unsafe { acl.read() };
        let acl_size = usize::from(header.AclSize);
        if !(2..=4).contains(&header.AclRevision) || acl_size < size_of::<ACL>() || acl_size > room
        {
            return None;
        }
        let mut aces = Vec::new();
        let mut offset = size_of::<ACL>();
        for _ in 0..header.AceCount {
            let left = acl_size - offset;
            if left < size_of::<ACE_HEADER>() {
                return None;
            }
            let ace = unsafe { acl.cast::<u8>().add(offset) };
            let size = usize::from(unsafe { ace.cast::<ACE_HEADER>().read() }.AceSize);
            if size < size_of::<ACE_HEADER>() || !size.is_multiple_of(align) || size > left {
                return None;
            }
            aces.push(ace.cast_mut().cast::<c_void>());
            offset += size;
        }
        Some(aces)
    }

    unsafe fn read_allow_ace(ace: *mut c_void) -> Option<(ACCESS_ALLOWED_ACE, PSID)> {
        let header = unsafe { ace.cast::<ACE_HEADER>().read() };
        let ace_size = usize::from(header.AceSize);
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE || ace_size < size_of::<ACCESS_ALLOWED_ACE>() {
            return None;
        }
        let sid_offset = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
        let sid_space = ace_size - sid_offset;
        if sid_space < offset_of!(SID, SubAuthority) {
            return None;
        }
        let sid = unsafe { ace.cast::<u8>().add(sid_offset) };
        let count = unsafe { sid.add(offset_of!(SID, SubAuthorityCount)).read() };
        if unsafe { GetSidLengthRequired(count) } as usize > sid_space
            || unsafe { IsValidSid(sid.cast()) } == 0
            || unsafe { GetLengthSid(sid.cast()) } as usize > sid_space
        {
            return None;
        }
        Some((
            unsafe { ace.cast::<ACCESS_ALLOWED_ACE>().read() },
            sid.cast(),
        ))
    }

    fn sid_matches_any(candidate: PSID, allowed: &[PSID]) -> bool {
        allowed
            .iter()
            .any(|&sid| !sid.is_null() && unsafe { EqualSid(candidate, sid) } != 0)
    }

    pub(crate) fn verify_security_descriptor(
        descriptor: &mut [u64],
        current_user: PSID,
        allowed_principals: &[PSID],
    ) -> bool {
        let held = size_of_val(descriptor);
        let sd_ptr = descriptor.as_mut_ptr().cast();
        let mut control = 0u16;
        let mut rev = 0u32;
        if unsafe { GetSecurityDescriptorControl(sd_ptr, &mut control, &mut rev) } == 0 {
            return false;
        }
        if (control & SE_DACL_PROTECTED) == 0 {
            return false;
        }
        let mut owner: PSID = null_mut();
        let mut owner_defaulted = 0;
        if unsafe { GetSecurityDescriptorOwner(sd_ptr, &mut owner, &mut owner_defaulted) } == 0
            || owner.is_null()
            || !sid_matches_any(owner, &[current_user])
        {
            return false;
        }
        let mut dacl_present = 0;
        let mut dacl_defaulted = 0;
        let mut dacl: *mut ACL = null_mut();
        if unsafe {
            GetSecurityDescriptorDacl(sd_ptr, &mut dacl_present, &mut dacl, &mut dacl_defaulted)
        } == 0
            || dacl_present == 0
            || dacl.is_null()
        {
            return false;
        }
        let room = (dacl as usize)
            .checked_sub(sd_ptr as usize)
            .and_then(|offset| held.checked_sub(offset))
            .unwrap_or(0);
        let Some(aces) = (unsafe { bounded_aces(dacl, room) }) else {
            return false;
        };
        let mut saw_allow = false;
        for ace_raw in aces {
            let header = unsafe { ace_raw.cast::<ACE_HEADER>().read() };
            match header.AceType {
                ACCESS_DENIED_ACE_TYPE => {}
                ACCESS_ALLOWED_ACE_TYPE => {
                    let Some((_, ace_sid)) = (unsafe { read_allow_ace(ace_raw) }) else {
                        return false;
                    };
                    if !sid_matches_any(ace_sid, allowed_principals) {
                        return false;
                    }
                    saw_allow = true;
                }
                _ => return false,
            }
        }
        saw_allow
    }

    fn read_handle_security_descriptor(handle: HANDLE) -> Option<Vec<u64>> {
        let requested = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let mut needed = 0u32;
        unsafe {
            GetKernelObjectSecurity(handle, requested, null_mut(), 0, &mut needed);
        }
        let err = unsafe { GetLastError() };
        if err != ERROR_INSUFFICIENT_BUFFER && err != 0 {
            return None;
        }
        let words = (needed as usize)
            .max(size_of::<SECURITY_DESCRIPTOR>())
            .div_ceil(8);
        let mut sd_buf = vec![0u64; words];
        if unsafe {
            GetKernelObjectSecurity(
                handle,
                requested,
                sd_buf.as_mut_ptr().cast(),
                (sd_buf.len() * 8) as u32,
                &mut needed,
            )
        } == 0
        {
            return None;
        }
        Some(sd_buf)
    }

    pub(crate) fn write_private_file(path: &Path, data: &[u8]) -> io::Result<()> {
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "private record path has no parent directory",
            )
        })?;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            use std::os::windows::fs::MetadataExt;
            if meta.file_type().is_symlink()
                || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing to follow symlink or reparse point for private record",
                ));
            }
        }
        let user = TokenSid::user()?;
        let system = WellKnownSid::new(WinLocalSystemSid)?;
        let admins = WellKnownSid::new(WinBuiltinAdministratorsSid)?;
        let sids = [user.as_psid(), system.as_psid(), admins.as_psid()];

        let ace_overhead = size_of::<ACCESS_ALLOWED_ACE>() - size_of::<u32>();
        let acl_bytes = size_of::<ACL>()
            + sids
                .iter()
                .map(|&sid| ace_overhead + unsafe { GetLengthSid(sid) } as usize)
                .sum::<usize>();
        let acl_words = acl_bytes.div_ceil(4);
        let mut acl_buf = vec![0u32; acl_words];
        let acl_ptr: *mut ACL = acl_buf.as_mut_ptr().cast();
        if unsafe { InitializeAcl(acl_ptr, (acl_words * 4) as u32, ACL_REVISION) } == 0 {
            return Err(io::Error::last_os_error());
        }
        for &sid in &sids {
            if unsafe { AddAccessAllowedAceEx(acl_ptr, ACL_REVISION, 0, FILE_ALL_ACCESS, sid) } == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        let mut sd: SECURITY_DESCRIPTOR = unsafe { std::mem::zeroed() };
        let sd_ptr: *mut c_void = (&mut sd as *mut SECURITY_DESCRIPTOR).cast();
        if unsafe { InitializeSecurityDescriptor(sd_ptr, SECURITY_DESCRIPTOR_REVISION) } == 0
            || unsafe { SetSecurityDescriptorOwner(sd_ptr, user.as_psid(), 0) } == 0
            || unsafe { SetSecurityDescriptorDacl(sd_ptr, 1, acl_ptr, 0) } == 0
            || unsafe { SetSecurityDescriptorControl(sd_ptr, SE_DACL_PROTECTED, SE_DACL_PROTECTED) }
                == 0
        {
            return Err(io::Error::last_os_error());
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd_ptr,
            bInheritHandle: 0,
        };
        let mut nonce = [0u8; 4];
        getrandom::fill(&mut nonce).map_err(|_| io::Error::other("random temp name failed"))?;
        let tmp_name = format!(
            ".engine.adoption.{}.{}.tmp",
            std::process::id(),
            nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let tmp_path = parent.join(tmp_name);
        let tmp_wide: Vec<u16> = tmp_path.as_os_str().encode_wide().chain([0]).collect();
        let raw = unsafe {
            CreateFileW(
                tmp_wide.as_ptr(),
                GENERIC_WRITE,
                0,
                &sa,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut file = std::fs::File::from(unsafe { OwnedHandle::from_raw_handle(raw.cast()) });
        if let Err(err) = file.write_all(data).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
        drop(file);

        let dst_wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        if unsafe {
            MoveFileExW(
                tmp_wide.as_ptr(),
                dst_wide.as_ptr(),
                MOVEFILE_REPLACE_EXISTING,
            )
        } == 0
        {
            let err = io::Error::last_os_error();
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
        Ok(())
    }

    pub(crate) fn read_private_file(path: &Path, max_bytes: u64) -> Option<String> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_DATA | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return None;
        }
        let file = std::fs::File::from(unsafe { OwnedHandle::from_raw_handle(raw.cast()) });
        let handle = file.as_raw_handle().cast();
        if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
            return None;
        }
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
            return None;
        }
        if (info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)) != 0
        {
            return None;
        }
        let size = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
        if size > max_bytes {
            return None;
        }

        let user = TokenSid::user().ok()?;
        let system = WellKnownSid::new(WinLocalSystemSid).ok()?;
        let admins = WellKnownSid::new(WinBuiltinAdministratorsSid).ok()?;
        let allowed_principals = [user.as_psid(), system.as_psid(), admins.as_psid()];
        let mut sd = read_handle_security_descriptor(handle)?;
        if !verify_security_descriptor(&mut sd, user.as_psid(), &allowed_principals) {
            return None;
        }
        let mut text = String::new();
        file.take(max_bytes).read_to_string(&mut text).ok()?;
        Some(text)
    }

    #[cfg(test)]
    pub(crate) fn current_user_and_admins_sids() -> (TokenSid, WellKnownSid, WellKnownSid) {
        (
            TokenSid::user().unwrap(),
            WellKnownSid::new(WinLocalSystemSid).unwrap(),
            WellKnownSid::new(WinBuiltinAdministratorsSid).unwrap(),
        )
    }
}
