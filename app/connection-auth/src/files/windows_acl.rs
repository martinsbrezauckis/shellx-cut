//! Current-user-only Windows ACL creation and validation for metadata files.

use std::ffi::c_void;
use std::mem::offset_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, LocalFree, GENERIC_ALL, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetLengthSid, GetSecurityDescriptorControl, GetSidLengthRequired,
    GetTokenInformation, IsValidSid, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    PSID, SECURITY_ATTRIBUTES, SE_DACL_PROTECTED, SID, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ALL_ACCESS,
    FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_WRITE_ATTRIBUTES,
    FILE_WRITE_DATA, FILE_WRITE_EA, OPEN_EXISTING, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Memory::LocalSize;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::map_error;
use crate::{StoreError, StoreResult};

// [MS-DTYP] constants not re-exported without Win32_System_SystemServices.
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_DENIED_ACE_TYPE: u8 = 1;

/// How many bytes `block` (of `length` bytes) holds from `inner` onwards;
/// zero when `inner` is not inside it.
fn room_from(block: *const c_void, length: usize, inner: *const ACL) -> usize {
    match (inner as usize).checked_sub(block as usize) {
        Some(offset) if offset < length => length - offset,
        _ => 0,
    }
}

/// Every entry of a DACL, or `None` unless the ACL fits in the `room` bytes
/// its holder has and each of its `AceCount` entries has a whole header and a
/// declared size that stays inside the ACL.
///
/// Entries are found from the sizes checked here (not with `GetAce`, which
/// follows them unchecked). Each returned pointer is DWORD-aligned: the ACL
/// start is checked, the first entry follows the 8-byte ACL header, and every
/// accepted size is a multiple of 4.
///
/// # Safety
/// `acl` must be null or point to `room` readable bytes that stay live while
/// the returned pointers are used.
unsafe fn bounded_aces(acl: *const ACL, room: usize) -> Option<Vec<*mut c_void>> {
    let align = size_of::<u32>();
    if acl.is_null() || !(acl as usize).is_multiple_of(align) || room < size_of::<ACL>() {
        return None;
    }
    let header = unsafe { acl.read() };
    let acl_size = usize::from(header.AclSize);
    // 2..=4 are the ACL revisions Windows defines.
    if !(2..=4).contains(&header.AclRevision) || acl_size < size_of::<ACL>() || acl_size > room {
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

/// # Safety
/// `ace` must be an entry returned by `bounded_aces` (or point to a live,
/// DWORD-aligned buffer holding at least a header and its declared size). The
/// caller must keep it live while using the returned SID.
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
    // Bound the SID before passing its pointer to any Windows SID reader.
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

pub(super) fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn sid_text(sid: *mut c_void) -> StoreResult<String> {
    let mut raw = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut raw) } == 0 || raw.is_null() {
        return Err(StoreError::Io);
    }
    let mut n = 0;
    while unsafe { *raw.add(n) } != 0 {
        n += 1;
        if n > 256 {
            unsafe { LocalFree(raw.cast::<c_void>()) };
            return Err(StoreError::Io);
        }
    }
    let text = String::from_utf16(unsafe { std::slice::from_raw_parts(raw, n) })
        .map_err(|_| StoreError::Io);
    unsafe { LocalFree(raw.cast::<c_void>()) };
    text
}

fn privileged_or_current(sid: *mut c_void, user: &UserSid) -> StoreResult<bool> {
    if unsafe { EqualSid(sid, user.ptr()) } != 0 {
        return Ok(true);
    }
    let text = sid_text(sid)?;
    Ok(matches!(text.as_str(), "S-1-5-18" | "S-1-5-32-544"))
}

pub(super) struct UserSid {
    // TOKEN_USER is pointer-aligned inside this storage and owns the pointed-to SID.
    token_info: Vec<usize>,
    text: String,
}

impl UserSid {
    pub(super) fn current() -> StoreResult<Self> {
        let mut token: HANDLE = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(StoreError::Io);
        }
        let mut length = 0;
        unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut length) };
        if length == 0 || length > 65536 {
            unsafe { CloseHandle(token) };
            return Err(StoreError::Io);
        }
        let mut token_info = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                token_info.as_mut_ptr().cast::<c_void>(),
                length,
                &mut length,
            )
        };
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(StoreError::Io);
        }
        let sid = unsafe { (*(token_info.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        if sid.is_null() {
            return Err(StoreError::Io);
        }
        Ok(Self {
            token_info,
            text: sid_text(sid)?,
        })
    }

    fn ptr(&self) -> *mut c_void {
        unsafe { (*(self.token_info.as_ptr().cast::<TOKEN_USER>())).User.Sid }
    }
}

pub(super) struct PrivateDescriptor(*mut c_void);

impl PrivateDescriptor {
    pub(super) fn new(user: &UserSid) -> StoreResult<Self> {
        // Explicit owner and protected DACL for the current SID. An elevated
        // token can otherwise choose Administrators as the default owner.
        let sddl = format!("O:{}D:P(A;;FA;;;{})", user.text, user.text);
        let wide_sddl: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
        let mut descriptor = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide_sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(StoreError::Io);
        }
        Ok(Self(descriptor))
    }

    pub(super) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for PrivateDescriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

pub(super) fn open_and_check(
    path: &Path,
    expect_dir: bool,
    user: &UserSid,
) -> StoreResult<OwnedHandle> {
    let path = wide(path);
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_READ_ATTRIBUTES | READ_CONTROL | if expect_dir { 0 } else { FILE_GENERIC_READ },
            FILE_SHARE_READ | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT
                | if expect_dir {
                    FILE_FLAG_BACKUP_SEMANTICS
                } else {
                    0
                },
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(map_error());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    validate_handle(handle.as_raw_handle(), expect_dir, user)?;
    Ok(handle)
}

/// Existing state homes may have standard SYSTEM and Administrators ACEs.
/// Other accounts may read a parent name, but cannot create, replace, delete,
/// or alter the protected child folder through the parent's ACL.
pub(super) fn open_and_check_home(path: &Path, user: &UserSid) -> StoreResult<OwnedHandle> {
    let path = wide(path);
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_READ_ATTRIBUTES | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(map_error());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
        return Err(StoreError::Io);
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
    {
        return Err(StoreError::UnsafeProfile);
    }
    check_home_acl(handle.as_raw_handle(), user)?;
    Ok(handle)
}

fn check_home_acl(handle: HANDLE, user: &UserSid) -> StoreResult<()> {
    let mut owner = ptr::null_mut();
    let mut acl: *mut ACL = ptr::null_mut();
    let mut sd = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut sd,
        )
    };
    if status != 0 || sd.is_null() {
        return Err(StoreError::Io);
    }
    let room = room_from(sd, unsafe { LocalSize(sd) }, acl);
    let result = unsafe { check_home_dacl(owner, acl, room, user) };
    unsafe { LocalFree(sd) };
    result
}

/// The home folder decision for one owner and DACL.
///
/// # Safety
/// `owner` must be null or a live SID; `acl` must be null or point to `room`
/// readable bytes.
unsafe fn check_home_dacl(
    owner: PSID,
    acl: *mut ACL,
    room: usize,
    user: &UserSid,
) -> StoreResult<()> {
    const MUTATING: u32 = FILE_WRITE_DATA
        | FILE_APPEND_DATA
        | FILE_WRITE_EA
        | FILE_WRITE_ATTRIBUTES
        | FILE_DELETE_CHILD
        | DELETE
        | WRITE_DAC
        | WRITE_OWNER
        | GENERIC_ALL
        | GENERIC_WRITE;
    if owner.is_null() || acl.is_null() || !privileged_or_current(owner, user)? {
        return Err(StoreError::UnsafeProfile);
    }
    // All entries are bounded before any one of them is skipped or trusted.
    let Some(aces) = (unsafe { bounded_aces(acl, room) }) else {
        return Err(StoreError::UnsafeProfile);
    };
    for ace in aces {
        let header = unsafe { ace.cast::<ACE_HEADER>().read() };
        if !matches!(
            header.AceType,
            ACCESS_ALLOWED_ACE_TYPE | ACCESS_DENIED_ACE_TYPE
        ) {
            return Err(StoreError::UnsafeProfile);
        }
        if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0
            || header.AceType == ACCESS_DENIED_ACE_TYPE
        {
            // Inherit-only ACEs do not act on this folder; explicit child
            // DACLs are protected. Deny ACEs grant no access.
            continue;
        }
        let Some((allowed, ace_sid)) = (unsafe { read_allow_ace(ace) }) else {
            return Err(StoreError::UnsafeProfile);
        };
        if allowed.Mask & MUTATING != 0 && !privileged_or_current(ace_sid, user)? {
            return Err(StoreError::UnsafeProfile);
        }
    }
    Ok(())
}

pub(super) fn validate_handle(handle: HANDLE, expect_dir: bool, user: &UserSid) -> StoreResult<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(StoreError::Io);
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != expect_dir
        || (!expect_dir && info.nNumberOfLinks != 1)
    {
        return Err(StoreError::UnsafeProfile);
    }
    check_acl(handle, user)
}

fn check_acl(handle: HANDLE, user: &UserSid) -> StoreResult<()> {
    let mut owner = ptr::null_mut();
    let mut acl: *mut ACL = ptr::null_mut();
    let mut sd = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut sd,
        )
    };
    if status != 0 {
        return Err(StoreError::Io);
    }
    if sd.is_null() {
        return Err(StoreError::Io);
    }
    let room = room_from(sd, unsafe { LocalSize(sd) }, acl);
    let result = unsafe { check_private_dacl(sd, owner, acl, room, user) };
    unsafe { LocalFree(sd) };
    result
}

/// The strict decision for a private file or folder: owned by this user, with
/// a protected DACL whose sole entry grants this user full access.
///
/// # Safety
/// `sd` must be a live security descriptor; `owner` must be null or a live
/// SID; `acl` must be null or point to `room` readable bytes.
unsafe fn check_private_dacl(
    sd: PSECURITY_DESCRIPTOR,
    owner: PSID,
    acl: *mut ACL,
    room: usize,
    user: &UserSid,
) -> StoreResult<()> {
    unsafe {
        let mut control = 0;
        let mut revision = 0;
        let ace = match bounded_aces(acl, room).as_deref() {
            Some(&[sole]) => sole,
            _ => return Err(StoreError::UnsafeProfile),
        };
        if owner.is_null()
            || EqualSid(owner, user.ptr()) == 0
            || GetSecurityDescriptorControl(sd, &mut control, &mut revision) == 0
            || control & SE_DACL_PROTECTED == 0
        {
            Err(StoreError::UnsafeProfile)
        } else if let Some((allowed, ace_sid)) = read_allow_ace(ace) {
            if allowed.Header.AceFlags != 0
                || allowed.Mask != FILE_ALL_ACCESS
                || EqualSid(ace_sid, user.ptr()) == 0
            {
                Err(StoreError::UnsafeProfile)
            } else {
                Ok(())
            }
        } else {
            Err(StoreError::UnsafeProfile)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::CopySid;

    #[test]
    fn allow_ace_requires_a_complete_allow_entry_and_sid() {
        let user = UserSid::current().unwrap();
        let sid_size = unsafe { GetLengthSid(user.ptr()) };
        let sid_offset = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
        let ace_size = sid_offset + sid_size as usize;
        assert!(ace_size > sid_offset + offset_of!(SID, SubAuthority));
        let mut storage = vec![0u32; ace_size.div_ceil(size_of::<u32>())];
        let ace = storage.as_mut_ptr().cast::<ACCESS_ALLOWED_ACE>();
        let sid = unsafe { ace.cast::<u8>().add(sid_offset) };
        unsafe {
            (*ace).Header = ACE_HEADER {
                AceType: ACCESS_ALLOWED_ACE_TYPE,
                AceFlags: 0,
                AceSize: ace_size.try_into().unwrap(),
            };
            (*ace).Mask = FILE_ALL_ACCESS;
            assert_ne!(CopySid(sid_size, sid.cast(), user.ptr()), 0);
            let (allowed, parsed_sid) = read_allow_ace(ace.cast()).unwrap();
            assert_eq!(allowed.Mask, FILE_ALL_ACCESS);
            assert_ne!(EqualSid(parsed_sid, user.ptr()), 0);

            (*ace).Header.AceType = 1; // ACCESS_DENIED_ACE_TYPE
            assert!(read_allow_ace(ace.cast()).is_none());
            (*ace).Header.AceType = ACCESS_ALLOWED_ACE_TYPE;

            (*ace).Header.AceSize = (size_of::<ACCESS_ALLOWED_ACE>() - 1) as u16;
            assert!(read_allow_ace(ace.cast()).is_none());
            (*ace).Header.AceSize = size_of::<ACCESS_ALLOWED_ACE>() as u16;
            assert!(read_allow_ace(ace.cast()).is_none());
            (*ace).Header.AceSize = (sid_offset + offset_of!(SID, SubAuthority)) as u16;
            assert!(read_allow_ace(ace.cast()).is_none());
            (*ace).Header.AceSize = (ace_size - 1) as u16;
            assert!(read_allow_ace(ace.cast()).is_none());

            (*ace).Header.AceSize = ace_size.try_into().unwrap();
            sid.write(0); // Invalid SID revision
            assert!(read_allow_ace(ace.cast()).is_none());
        }
    }

    #[test]
    fn allow_ace_refuses_a_header_without_reading_a_body() {
        let mut storage = [0u32; 1];
        let header = storage.as_mut_ptr().cast::<ACE_HEADER>();
        unsafe {
            header.write(ACE_HEADER {
                AceType: ACCESS_ALLOWED_ACE_TYPE,
                AceFlags: 0,
                AceSize: size_of::<ACE_HEADER>() as u16,
            });
            assert!(read_allow_ace(header.cast()).is_none());
        }
    }

    const EVERYONE: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];
    const DENY: u8 = 1;
    const UNKNOWN: u8 = 0x42;

    fn sid_bytes(user: &UserSid) -> Vec<u8> {
        let length = unsafe { GetLengthSid(user.ptr()) } as usize;
        unsafe { std::slice::from_raw_parts(user.ptr().cast::<u8>(), length) }.to_vec()
    }

    /// One access entry: header, mask and SID, with a truthful declared size.
    fn ace(kind: u8, flags: u32, mask: u32, sid: &[u8]) -> Vec<u8> {
        let mut entry = vec![kind, flags as u8];
        entry.extend((8 + sid.len() as u16).to_le_bytes());
        entry.extend(mask.to_le_bytes());
        entry.extend(sid);
        entry
    }

    fn declaring(mut entry: Vec<u8>, size: usize) -> Vec<u8> {
        entry[2..4].copy_from_slice(&(size as u16).to_le_bytes());
        entry
    }

    /// A prepared DACL. `room` is how many bytes its holder really has for it.
    struct Dacl {
        bytes: Vec<u8>,
        room: usize,
    }

    impl Dacl {
        fn new(entries: &[Vec<u8>]) -> Self {
            let body: Vec<u8> = entries.concat();
            let mut bytes = vec![2, 0];
            bytes.extend((8 + body.len() as u16).to_le_bytes());
            bytes.extend((entries.len() as u16).to_le_bytes());
            bytes.extend([0, 0]);
            bytes.extend(body);
            let room = bytes.len();
            Self { bytes, room }
        }

        fn declared_size(mut self, size: usize) -> Self {
            self.bytes[2..4].copy_from_slice(&(size as u16).to_le_bytes());
            self
        }

        fn declared_count(mut self, count: u16) -> Self {
            self.bytes[4..6].copy_from_slice(&count.to_le_bytes());
            self
        }

        fn held_in(mut self, room: usize) -> Self {
            self.room = room;
            self
        }

        /// Aligned storage with zeroed slack past the ACL, so that a reader
        /// that ignores the bounds still stays inside this allocation.
        fn words(&self) -> Vec<u32> {
            let mut words = vec![0u32; self.bytes.len().div_ceil(4) + 64];
            for (index, byte) in self.bytes.iter().enumerate() {
                words[index / 4] |= u32::from(*byte) << (8 * (index % 4));
            }
            words
        }
    }

    fn home(user: &UserSid, dacl: &Dacl) -> StoreResult<()> {
        let mut words = dacl.words();
        let acl = words.as_mut_ptr().cast();
        unsafe { check_home_dacl(user.ptr(), acl, dacl.room, user) }
    }

    fn private(user: &UserSid, dacl: &Dacl) -> StoreResult<()> {
        let descriptor = PrivateDescriptor::new(user).unwrap();
        let mut words = dacl.words();
        let acl = words.as_mut_ptr().cast();
        unsafe { check_private_dacl(descriptor.0, user.ptr(), acl, dacl.room, user) }
    }

    fn wrong_cases(
        check: impl Fn(&Dacl) -> StoreResult<()>,
        cases: Vec<(&'static str, bool, Dacl)>,
    ) -> Vec<&'static str> {
        cases
            .into_iter()
            .filter(|(_, accept, dacl)| match check(dacl) {
                Ok(()) => !accept,
                Err(StoreError::UnsafeProfile) => *accept,
                Err(_) => true,
            })
            .map(|(name, _, _)| name)
            .collect()
    }

    #[test]
    fn home_validator_keeps_its_decisions_on_well_formed_acls() {
        let user = UserSid::current().unwrap();
        let me = sid_bytes(&user);
        let mine = ace(0, 0, FILE_ALL_ACCESS, &me);
        let other_reads = ace(0, 0, FILE_GENERIC_READ, &EVERYONE);
        let other_writes = ace(0, 0, FILE_WRITE_DATA, &EVERYONE);
        let other_inherit_only = ace(0, INHERIT_ONLY_ACE, FILE_ALL_ACCESS, &EVERYONE);
        let other_denied = ace(DENY, 0, FILE_ALL_ACCESS, &EVERYONE);
        let wrong = wrong_cases(
            |dacl| home(&user, dacl),
            vec![
                ("empty", true, Dacl::new(&[])),
                (
                    "own full access",
                    true,
                    Dacl::new(std::slice::from_ref(&mine)),
                ),
                (
                    "own, other read, other inherit-only, deny",
                    true,
                    Dacl::new(&[other_denied, mine.clone(), other_reads, other_inherit_only]),
                ),
                ("other may write", false, Dacl::new(&[mine, other_writes])),
            ],
        );
        assert!(wrong.is_empty(), "wrong decisions: {wrong:?}");
    }

    #[test]
    fn home_validator_refuses_unknown_and_out_of_bounds_entries() {
        let user = UserSid::current().unwrap();
        let me = sid_bytes(&user);
        let mine = ace(0, 0, FILE_ALL_ACCESS, &me);
        let length = mine.len();
        let deny = ace(DENY, 0, FILE_ALL_ACCESS, &EVERYONE);
        let inherit_only = ace(0, INHERIT_ONLY_ACE, FILE_ALL_ACCESS, &EVERYONE);
        let one = |entry: Vec<u8>| Dacl::new(&[entry]);
        let wrong = wrong_cases(
            |dacl| home(&user, dacl),
            vec![
                (
                    "unknown type, inherit-only",
                    false,
                    one(ace(UNKNOWN, INHERIT_ONLY_ACE, 0, &EVERYONE)),
                ),
                ("unknown type", false, one(ace(UNKNOWN, 0, 0, &EVERYONE))),
                (
                    "allow past ACL end",
                    false,
                    one(declaring(mine.clone(), length + 4)),
                ),
                ("deny past ACL end", false, one(declaring(deny.clone(), 64))),
                (
                    "inherit-only past ACL end",
                    false,
                    one(declaring(inherit_only.clone(), 64)),
                ),
                ("deny of size 0", false, one(declaring(deny.clone(), 0))),
                (
                    "deny shorter than a header",
                    false,
                    one(declaring(deny.clone(), 2)),
                ),
                (
                    "inherit-only of unaligned size",
                    false,
                    one(declaring(inherit_only, 18)),
                ),
                (
                    "second entry has no header",
                    false,
                    one(mine.clone()).declared_count(2),
                ),
                (
                    "second entry has half a header",
                    false,
                    one(mine.clone())
                        .declared_count(2)
                        .declared_size(8 + length + 2),
                ),
                (
                    "bad entry after a good one",
                    false,
                    Dacl::new(&[mine.clone(), declaring(deny, 64)]),
                ),
                (
                    "ACL larger than its buffer",
                    false,
                    one(mine.clone()).held_in(8 + length - 4),
                ),
                ("ACL header cut off", false, Dacl::new(&[]).held_in(4)),
                (
                    "ACL size below its header",
                    false,
                    Dacl::new(&[]).declared_size(4),
                ),
            ],
        );
        assert!(wrong.is_empty(), "wrong decisions: {wrong:?}");
    }

    #[test]
    fn private_validator_accepts_only_this_users_whole_sole_entry() {
        let user = UserSid::current().unwrap();
        let me = sid_bytes(&user);
        let mine = ace(0, 0, FILE_ALL_ACCESS, &me);
        let length = mine.len();
        let one = |entry: Vec<u8>| Dacl::new(&[entry]);
        let wrong = wrong_cases(
            |dacl| private(&user, dacl),
            vec![
                ("own full access", true, one(mine.clone())),
                (
                    "another account",
                    false,
                    one(ace(0, 0, FILE_ALL_ACCESS, &EVERYONE)),
                ),
                ("deny", false, one(ace(DENY, 0, FILE_ALL_ACCESS, &me))),
                (
                    "two entries",
                    false,
                    Dacl::new(&[mine.clone(), mine.clone()]),
                ),
                ("empty", false, Dacl::new(&[])),
                (
                    "entry past ACL end",
                    false,
                    one(declaring(mine.clone(), length + 4)),
                ),
                (
                    "entry has no header",
                    false,
                    Dacl::new(&[]).declared_count(1),
                ),
                (
                    "ACL larger than its buffer",
                    false,
                    one(mine.clone()).held_in(8 + length - 4),
                ),
                ("ACL header cut off", false, one(mine).held_in(4)),
            ],
        );
        assert!(wrong.is_empty(), "wrong decisions: {wrong:?}");
    }

    #[test]
    fn acl_room_is_what_the_holding_block_has_left() {
        let block = 0x1000 as *const c_void;
        let at = |address: usize| room_from(block, 64, address as *const ACL);
        assert_eq!(at(0x1000), 64);
        assert_eq!(at(0x1000 + 20), 44);
        assert_eq!(at(0x1000 + 64), 0);
        assert_eq!(at(0x0ffc), 0);
        assert_eq!(at(0), 0);
    }

    #[test]
    fn real_private_folders_and_files_pass_their_own_checks() {
        use super::super::{ensure_private_dir, ensure_private_home, read_private, write_private};
        let base = std::env::temp_dir().join(format!("cut-acl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir(&base).unwrap();
        let root = base.join("root");
        let home = root.join("home");
        let file = home.join("profile");
        ensure_private_dir(&root).unwrap();
        ensure_private_home(&home).unwrap();
        ensure_private_home(&home).unwrap();
        ensure_private_dir(&home).unwrap();
        write_private(&file, b"one").unwrap();
        write_private(&file, b"two").unwrap();
        assert_eq!(read_private(&file).unwrap().unwrap(), b"two");
        std::fs::remove_dir_all(&base).unwrap();
    }
}
