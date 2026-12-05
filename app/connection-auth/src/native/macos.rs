//! File-based login Keychain adapter. The item's ACL names the signed Cut shell
//! and engine from the same installed bundle.
//! All calls run inside the parent's bounded native worker, never on a UI thread.
use crate::{SecretRecord, StoreError, StoreKey, StoreResult};
use core_foundation_sys::array::{kCFTypeArrayCallBacks, CFArrayCreate};
use core_foundation_sys::base::{kCFAllocatorDefault, CFRelease, CFTypeRef};
use core_foundation_sys::string::{kCFStringEncodingUTF8, CFStringCreateWithCString};
use security_framework_sys::base::{
    SecAccessRef, SecKeychainAttribute, SecKeychainAttributeList, SecKeychainItemRef,
    SecKeychainRef,
};
use security_framework_sys::keychain::SecKeychainFindGenericPassword;
use security_framework_sys::keychain_item::{
    SecKeychainItemDelete, SecKeychainItemFreeContent, SecKeychainItemModifyAttributesAndData,
};
use std::ffi::{c_void, CString};
use std::ptr;
use zeroize::{Zeroize, Zeroizing};

#[path = "macos_acl.rs"]
mod acl;
use acl::{trusted_application, trusted_paths};
#[path = "macos_access.rs"]
mod access;
#[path = "macos_login.rs"]
mod login;
#[path = "macos_parent.rs"]
mod parent;
#[path = "macos_test_store.rs"]
mod store_policy;

// Deprecated file-keychain APIs are deliberate: their per-item trusted-app ACL
// applies to both the signed shell and signed sidecar. Data-protection/iCloud
// items use access groups, which the current installed binaries do not share.
#[link(name = "Security", kind = "framework")]
extern "C" {
    fn SecKeychainGetStatus(keychain: SecKeychainRef, status: *mut u32) -> i32;
    fn SecAccessCreate(label: CFTypeRef, trusted: CFTypeRef, out: *mut SecAccessRef) -> i32;
    fn SecKeychainItemCopyContent(
        item: SecKeychainItemRef,
        class: *mut u32,
        attributes: *mut SecKeychainAttributeList,
        length: *mut u32,
        data: *mut *mut c_void,
    ) -> i32;
    fn SecKeychainItemCreateFromContent(
        class: u32,
        attributes: *const SecKeychainAttributeList,
        len: u32,
        data: *const c_void,
        keychain: SecKeychainRef,
        access: SecAccessRef,
        item: *mut SecKeychainItemRef,
    ) -> i32;
}

const GENERIC_PASSWORD: u32 = u32::from_be_bytes(*b"genp");
const SERVICE_ATTR: u32 = u32::from_be_bytes(*b"svce");
const ACCOUNT_ATTR: u32 = u32::from_be_bytes(*b"acct");
const UNLOCKED: u32 = 1;

struct OwnedRef(CFTypeRef);
impl Drop for OwnedRef {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

fn map_status(code: i32) -> StoreError {
    match code {
        -25300 => StoreError::Missing,
        -25308 | -25315 => StoreError::Locked,
        -25293 | -128 | -25292 => StoreError::Denied,
        -25291 | -25294 | -25307 => StoreError::Unavailable,
        _ => StoreError::Io,
    }
}

fn keychain(key: &StoreKey) -> StoreResult<OwnedRef> {
    store_policy::require_login_store(key)?;
    let owned = login::default_login_keychain()?;
    ensure_unlocked(&owned)?;
    Ok(owned)
}

pub(crate) fn verify_worker_parent(key: &StoreKey) -> StoreResult<()> {
    parent::verify_worker_parent(key)
}

fn ensure_unlocked(keychain: &OwnedRef) -> StoreResult<()> {
    let mut status = 0;
    let code = unsafe { SecKeychainGetStatus(keychain.0.cast_mut().cast(), &mut status) };
    if code != 0 {
        return Err(map_status(code));
    }
    if status & UNLOCKED == 0 {
        return Err(StoreError::Locked);
    }
    Ok(())
}

fn checked_len(bytes: &[u8]) -> StoreResult<u32> {
    u32::try_from(bytes.len()).map_err(|_| StoreError::Io)
}

fn find_item(keychain: &OwnedRef, key: &StoreKey) -> StoreResult<OwnedRef> {
    let service = key.service().as_bytes();
    let account = key.account().as_bytes();
    let mut item = ptr::null_mut();
    let code = unsafe {
        SecKeychainFindGenericPassword(
            keychain.0,
            checked_len(service)?,
            service.as_ptr().cast(),
            checked_len(account)?,
            account.as_ptr().cast(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut item,
        )
    };
    if code != 0 {
        let _item = OwnedRef(item.cast());
        return Err(map_status(code));
    }
    let owned = OwnedRef(item.cast());
    if item.is_null() {
        return Err(StoreError::Io);
    }
    Ok(owned)
}

fn read_item_data(item: &OwnedRef) -> StoreResult<SecretRecord> {
    let mut len = 0;
    let mut data = ptr::null_mut();
    let code = unsafe {
        SecKeychainItemCopyContent(
            item.0.cast_mut().cast(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut len,
            &mut data,
        )
    };
    let result = if code != 0 {
        Err(map_status(code))
    } else if data.is_null() || len != 41 {
        Err(StoreError::Corrupt)
    } else {
        let value = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len as usize) };
        SecretRecord::decode(value)
    };
    if !data.is_null() {
        // The Security.framework buffer contains plaintext until released.
        unsafe { std::slice::from_raw_parts_mut(data.cast::<u8>(), len as usize).zeroize() };
        unsafe { SecKeychainItemFreeContent(ptr::null_mut(), data) };
    }
    result
}

pub(crate) fn read(key: &StoreKey) -> StoreResult<SecretRecord> {
    trusted_paths(key)?;
    let store = keychain(key)?;
    let item = find_item(&store, key)?;
    // An attacker-owned colliding item must not become a Cut connection token.
    // Only the exact ACL shape and trusted apps created by this adapter qualify.
    access::verify_existing(&item, key).and_then(|_| read_item_data(&item))
}

pub(crate) fn write(key: &StoreKey, record: &SecretRecord) -> StoreResult<()> {
    trusted_paths(key)?;
    let store = keychain(key)?;
    let bytes = Zeroizing::new(record.encode());
    let length = checked_len(&bytes)?;
    let result = match find_item(&store, key) {
        Ok(item) => {
            // Mutate and verify the item's actual ACL before replacing bytes.
            // Unknown/broad owner or sensitive ACL layouts fail closed.
            access::narrow_existing(&item, key)?;
            let code = unsafe {
                SecKeychainItemModifyAttributesAndData(
                    item.0.cast_mut().cast(),
                    ptr::null(),
                    length,
                    bytes.as_ptr().cast(),
                )
            };
            if code == 0 {
                Ok(())
            } else {
                Err(map_status(code))
            }
        }
        Err(StoreError::Missing) => create_item(&store, key, &bytes),
        Err(error) => Err(error),
    };
    result?;
    // A successful write is acknowledged only after the new complete record
    // is retrievable; the caller advances its live generation afterward.
    let persisted = read(key)?;
    let persisted_bytes = Zeroizing::new(persisted.encode());
    if *persisted_bytes == *bytes {
        Ok(())
    } else {
        Err(StoreError::Io)
    }
}

pub(crate) fn delete(key: &StoreKey) -> StoreResult<()> {
    trusted_paths(key)?;
    let store = keychain(key)?;
    let item = find_item(&store, key)?;
    let code = unsafe { SecKeychainItemDelete(item.0.cast_mut().cast()) };
    if code == 0 {
        Ok(())
    } else {
        Err(map_status(code))
    }
}

fn create_item(store: &OwnedRef, key: &StoreKey, bytes: &[u8]) -> StoreResult<()> {
    let access = create_access(key)?;
    let service = key.service().as_bytes();
    let account = key.account().as_bytes();
    let mut attrs = [
        SecKeychainAttribute {
            tag: SERVICE_ATTR,
            length: checked_len(service)?,
            data: service.as_ptr().cast_mut().cast(),
        },
        SecKeychainAttribute {
            tag: ACCOUNT_ATTR,
            length: checked_len(account)?,
            data: account.as_ptr().cast_mut().cast(),
        },
    ];
    let attr_list = SecKeychainAttributeList {
        count: 2,
        attr: attrs.as_mut_ptr(),
    };
    let mut item = ptr::null_mut();
    let code = unsafe {
        SecKeychainItemCreateFromContent(
            GENERIC_PASSWORD,
            &attr_list,
            checked_len(bytes)?,
            bytes.as_ptr().cast(),
            store.0.cast_mut().cast(),
            access.0.cast_mut().cast(),
            &mut item,
        )
    };
    let _item = OwnedRef(item.cast());
    if code == 0 {
        Ok(())
    } else {
        Err(map_status(code))
    }
}

fn create_access(key: &StoreKey) -> StoreResult<OwnedRef> {
    let paths = trusted_paths(key)?;
    let trusted: Vec<OwnedRef> = paths
        .iter()
        .map(|path| trusted_application(path))
        .collect::<StoreResult<_>>()?;
    let values: Vec<*const c_void> = trusted.iter().map(|reference| reference.0).collect();
    let list = OwnedRef(unsafe {
        CFArrayCreate(
            kCFAllocatorDefault,
            values.as_ptr(),
            values.len() as isize,
            &kCFTypeArrayCallBacks,
        )
        .cast()
    });
    if list.0.is_null() {
        return Err(StoreError::Io);
    }
    let label = CString::new("ShellX Cut connection").map_err(|_| StoreError::Io)?;
    let label_ref = OwnedRef(unsafe {
        CFStringCreateWithCString(kCFAllocatorDefault, label.as_ptr(), kCFStringEncodingUTF8).cast()
    });
    if label_ref.0.is_null() {
        return Err(StoreError::Io);
    }
    let mut access = ptr::null_mut();
    let code = unsafe { SecAccessCreate(label_ref.0, list.0, &mut access) };
    if code != 0 {
        return Err(map_status(code));
    }
    Ok(OwnedRef(access.cast()))
}
