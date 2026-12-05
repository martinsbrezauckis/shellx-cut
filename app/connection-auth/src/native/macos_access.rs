//! Narrow an existing login-Keychain item's ACL before replacing its secret.
//! The file Keychain requires mutation of the item's own SecAccessRef; assigning
//! a newly created access reference does not reliably replace its ACL.

use super::{acl::trusted_application, acl::trusted_paths, map_status, OwnedRef};
use crate::{StoreError, StoreKey, StoreResult};
use core_foundation_sys::array::{
    kCFTypeArrayCallBacks, CFArrayCreate, CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef,
};
use core_foundation_sys::base::{kCFAllocatorDefault, CFEqual, CFTypeRef};
use core_foundation_sys::string::{kCFStringEncodingUTF8, CFStringCreateWithCString, CFStringRef};
use std::ffi::{c_void, CString};
use std::ptr;

#[link(name = "Security", kind = "framework")]
extern "C" {
    fn SecKeychainItemCopyAccess(item: *mut c_void, access: *mut *mut c_void) -> i32;
    fn SecKeychainItemSetAccess(item: *mut c_void, access: *mut c_void) -> i32;
    fn SecAccessCopyACLList(access: *mut c_void, list: *mut CFArrayRef) -> i32;
    fn SecACLCopyAuthorizations(acl: *const c_void) -> CFArrayRef;
    fn SecACLCopyContents(
        acl: *const c_void,
        apps: *mut CFArrayRef,
        description: *mut CFStringRef,
        prompt: *mut u16,
    ) -> i32;
    fn SecACLSetContents(
        acl: *const c_void,
        apps: CFArrayRef,
        description: CFStringRef,
        prompt: u16,
    ) -> i32;
    fn SecTrustedApplicationCopyData(app: *const c_void, data: *mut CFTypeRef) -> i32;

    static kSecACLAuthorizationChangeACL: CFStringRef;
    static kSecACLAuthorizationEncrypt: CFStringRef;
    static kSecACLAuthorizationDecrypt: CFStringRef;
    static kSecACLAuthorizationDerive: CFStringRef;
    static kSecACLAuthorizationExportClear: CFStringRef;
    static kSecACLAuthorizationExportWrapped: CFStringRef;
    static kSecACLAuthorizationMAC: CFStringRef;
    static kSecACLAuthorizationSign: CFStringRef;
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Role {
    Owner,
    Safe,
    Secret,
}

fn is_same(left: CFTypeRef, right: CFTypeRef) -> bool {
    !left.is_null() && !right.is_null() && unsafe { CFEqual(left, right) != 0 }
}

fn array_count(array: CFArrayRef) -> StoreResult<usize> {
    if array.is_null() {
        return Err(StoreError::Corrupt);
    }
    let count = unsafe { CFArrayGetCount(array) };
    usize::try_from(count).map_err(|_| StoreError::Corrupt)
}

fn authorizations(acl: *const c_void) -> StoreResult<Role> {
    let raw = unsafe { SecACLCopyAuthorizations(acl) };
    if raw.is_null() {
        return Err(StoreError::Corrupt);
    }
    let _auths = OwnedRef(raw.cast());
    let owner = unsafe { [kSecACLAuthorizationChangeACL] };
    let safe = unsafe { [kSecACLAuthorizationEncrypt] };
    let secret = unsafe {
        [
            kSecACLAuthorizationDecrypt,
            kSecACLAuthorizationDerive,
            kSecACLAuthorizationExportClear,
            kSecACLAuthorizationExportWrapped,
            kSecACLAuthorizationMAC,
            kSecACLAuthorizationSign,
        ]
    };
    for (role, expected) in [
        (Role::Owner, owner.as_slice()),
        (Role::Safe, safe.as_slice()),
        (Role::Secret, secret.as_slice()),
    ] {
        if array_count(raw)? != expected.len() {
            continue;
        }
        let all_found = expected.iter().all(|wanted| {
            (0..expected.len()).any(|index| {
                is_same(
                    unsafe { CFArrayGetValueAtIndex(raw, index as isize) },
                    (*wanted).cast(),
                )
            })
        });
        if all_found {
            return Ok(role);
        }
    }
    Err(StoreError::Corrupt)
}

struct Contents {
    apps: OwnedRef,
    _description: OwnedRef,
    prompt: u16,
}

fn contents(acl: *const c_void) -> StoreResult<Contents> {
    let mut apps = ptr::null();
    let mut description = ptr::null();
    let mut prompt = 0;
    let status = unsafe { SecACLCopyContents(acl, &mut apps, &mut description, &mut prompt) };
    let contents = Contents {
        apps: OwnedRef(apps.cast()),
        _description: OwnedRef(description.cast()),
        prompt,
    };
    if status != 0 {
        return Err(map_status(status));
    }
    if contents.prompt != 0 {
        return Err(StoreError::Corrupt);
    }
    Ok(contents)
}

fn app_identity(app: *const c_void) -> StoreResult<OwnedRef> {
    if app.is_null() {
        return Err(StoreError::Corrupt);
    }
    let mut data = ptr::null();
    let status = unsafe { SecTrustedApplicationCopyData(app, &mut data) };
    let data = OwnedRef(data);
    if status != 0 || data.0.is_null() {
        return Err(StoreError::Corrupt);
    }
    Ok(data)
}

fn exact_apps(actual: CFArrayRef, expected: &[OwnedRef]) -> StoreResult<bool> {
    if actual.is_null() || array_count(actual)? != expected.len() {
        return Ok(false);
    }
    let actual_data = (0..expected.len())
        .map(|index| app_identity(unsafe { CFArrayGetValueAtIndex(actual, index as isize) }))
        .collect::<StoreResult<Vec<_>>>()?;
    let expected_data = expected
        .iter()
        .map(|app| app_identity(app.0))
        .collect::<StoreResult<Vec<_>>>()?;
    Ok(actual_data.iter().all(|actual| {
        expected_data
            .iter()
            .filter(|expected| is_same(actual.0, expected.0))
            .count()
            == 1
    }) && expected_data.iter().all(|expected| {
        actual_data
            .iter()
            .filter(|actual| is_same(expected.0, actual.0))
            .count()
            == 1
    }))
}

/// Returns the sensitive ACL only while the copied ACL array stays live.
fn inspect(
    access: &OwnedRef,
    expected: Option<&[OwnedRef]>,
) -> StoreResult<(*const c_void, OwnedRef)> {
    let mut raw = ptr::null();
    let status = unsafe { SecAccessCopyACLList(access.0.cast_mut().cast(), &mut raw) };
    let list = OwnedRef(raw.cast());
    if status != 0 {
        return Err(map_status(status));
    }
    if raw.is_null() {
        return Err(StoreError::Corrupt);
    }
    if array_count(raw)? != 3 {
        return Err(StoreError::Corrupt);
    }
    let mut seen = [false; 3];
    let mut sensitive = ptr::null();
    for index in 0..3 {
        let acl = unsafe { CFArrayGetValueAtIndex(raw, index) };
        if acl.is_null() {
            return Err(StoreError::Corrupt);
        }
        let role = authorizations(acl)?;
        let slot = match role {
            Role::Owner => 0,
            Role::Safe => 1,
            Role::Secret => 2,
        };
        if seen[slot] {
            return Err(StoreError::Corrupt);
        }
        seen[slot] = true;
        let info = contents(acl)?;
        match role {
            Role::Owner if info.apps.0.is_null() || array_count(info.apps.0.cast())? != 0 => {
                return Err(StoreError::Corrupt);
            }
            Role::Safe if !info.apps.0.is_null() => return Err(StoreError::Corrupt),
            Role::Secret => {
                if let Some(expected) = expected {
                    if !exact_apps(info.apps.0.cast(), expected)? {
                        return Err(StoreError::Corrupt);
                    }
                }
                sensitive = acl;
            }
            _ => {}
        }
    }
    if !seen.into_iter().all(|value| value) {
        return Err(StoreError::Corrupt);
    }
    Ok((sensitive, list))
}

fn copy_access(item: &OwnedRef) -> StoreResult<OwnedRef> {
    let mut access = ptr::null_mut();
    let status = unsafe { SecKeychainItemCopyAccess(item.0.cast_mut().cast(), &mut access) };
    let access = OwnedRef(access.cast());
    if status != 0 {
        return Err(map_status(status));
    }
    if access.0.is_null() {
        return Err(StoreError::Corrupt);
    }
    Ok(access)
}

fn expected_apps(key: &StoreKey) -> StoreResult<Vec<OwnedRef>> {
    let trusted = trusted_paths(key)?
        .iter()
        .map(|path| trusted_application(path))
        .collect::<StoreResult<Vec<_>>>()?;
    if trusted.is_empty() || trusted.len() > 2 {
        return Err(StoreError::UnsafeProfile);
    }
    Ok(trusted)
}

pub(super) fn verify_existing(item: &OwnedRef, key: &StoreKey) -> StoreResult<()> {
    let trusted = expected_apps(key)?;
    let access = copy_access(item)?;
    inspect(&access, Some(&trusted)).map(|_| ())
}

pub(super) fn narrow_existing(item: &OwnedRef, key: &StoreKey) -> StoreResult<()> {
    let trusted = expected_apps(key)?;
    let values = trusted.iter().map(|app| app.0).collect::<Vec<_>>();
    let apps = OwnedRef(unsafe {
        CFArrayCreate(
            kCFAllocatorDefault,
            values.as_ptr(),
            values.len() as isize,
            &kCFTypeArrayCallBacks,
        )
        .cast()
    });
    if apps.0.is_null() {
        return Err(StoreError::Io);
    }
    let access = copy_access(item)?;
    let (acl, list) = inspect(&access, None)?;
    let info = contents(acl)?;
    // Never carry a colliding item's untrusted prompt text into the new ACL.
    let text = CString::new("ShellX Cut connection").map_err(|_| StoreError::Io)?;
    let label = OwnedRef(unsafe {
        CFStringCreateWithCString(kCFAllocatorDefault, text.as_ptr(), kCFStringEncodingUTF8).cast()
    });
    if label.0.is_null() {
        return Err(StoreError::Io);
    }
    let status = unsafe { SecACLSetContents(acl, apps.0.cast(), label.0.cast(), info.prompt) };
    if status != 0 {
        return Err(map_status(status));
    }
    drop(list);
    // Applying an ACL change may request genuine Keychain consent. The native
    // worker's deadline bounds a non-answering prompt; no consent is bypassed.
    let status =
        unsafe { SecKeychainItemSetAccess(item.0.cast_mut().cast(), access.0.cast_mut().cast()) };
    if status != 0 {
        return Err(map_status(status));
    }
    let applied = copy_access(item)?;
    inspect(&applied, Some(&trusted)).map(|_| ())
}
