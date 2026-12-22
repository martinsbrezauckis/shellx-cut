use super::*;
use windows_sys::Win32::Security::CopySid;

#[test]
fn allow_ace_requires_a_complete_allow_entry_and_sid() {
    let user = TokenSid::user().unwrap();
    let sid_size = unsafe { GetLengthSid(user.as_psid()) };
    let sid_offset = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
    let ace_size = sid_offset + sid_size as usize;
    assert!(ace_size > sid_offset + offset_of!(SID, SubAuthority));
    let mut storage = vec![0u32; ace_size.div_ceil(size_of::<u32>())];
    let ace = storage.as_mut_ptr().cast::<ACCESS_ALLOWED_ACE>();
    let sid = unsafe { ace.cast::<u8>().add(sid_offset) };
    unsafe {
        (*ace).Header = ACE_HEADER {
            AceType: ACCESS_ALLOWED_ACE_TYPE,
            AceFlags: (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE) as u8,
            AceSize: ace_size.try_into().unwrap(),
        };
        (*ace).Mask = FILE_ALL_ACCESS;
        assert_ne!(CopySid(sid_size, sid.cast(), user.as_psid()), 0);
        let (allowed, parsed_sid) = read_allow_ace(ace.cast()).unwrap();
        assert_eq!(allowed.Mask, FILE_ALL_ACCESS);
        assert_ne!(EqualSid(parsed_sid, user.as_psid()), 0);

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

const INHERITED: u32 = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
const EVERYONE: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];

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

fn dacl(entries: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = entries.concat();
    let mut bytes = vec![2, 0];
    bytes.extend((8 + body.len() as u16).to_le_bytes());
    bytes.extend((entries.len() as u16).to_le_bytes());
    bytes.extend([0, 0]);
    bytes.extend(body);
    bytes
}

fn with_u16(mut acl: Vec<u8>, at: usize, value: usize) -> Vec<u8> {
    acl[at..at + 2].copy_from_slice(&(value as u16).to_le_bytes());
    acl
}

/// A self-relative descriptor with a protected DACL, `user` as owner and
/// the DACL last, so that the buffer ends where the given ACL bytes end
/// (rounded up to the buffer's 8-byte words).
fn descriptor(user: &[u8], acl: &[u8]) -> Vec<u64> {
    // SE_SELF_RELATIVE | SE_DACL_PROTECTED | SE_DACL_PRESENT
    let mut bytes = vec![1, 0, 0x04, 0x90];
    let owner_at = 20u32;
    let acl_at = owner_at + user.len() as u32;
    for offset in [owner_at, 0, 0, acl_at] {
        bytes.extend(offset.to_le_bytes());
    }
    bytes.extend(user);
    bytes.extend(acl);
    bytes
        .chunks(8)
        .map(|chunk| {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            u64::from_le_bytes(word)
        })
        .collect()
}

#[test]
fn staging_validator_accepts_only_this_users_whole_sole_entry() {
    let token = TokenSid::user().unwrap();
    let length = unsafe { GetLengthSid(token.as_psid()) } as usize;
    let me = unsafe { std::slice::from_raw_parts(token.as_psid().cast::<u8>(), length) };
    let mine = ace(0, INHERITED, FILE_ALL_ACCESS, me);
    let size = mine.len();
    let one = |entry: Vec<u8>| dacl(&[entry]);
    let cases: Vec<(&str, bool, Vec<u8>)> = vec![
        ("own full access", true, one(mine.clone())),
        (
            "another account",
            false,
            one(ace(0, INHERITED, FILE_ALL_ACCESS, &EVERYONE)),
        ),
        ("deny", false, one(ace(1, INHERITED, FILE_ALL_ACCESS, me))),
        (
            "unknown type",
            false,
            one(ace(0x42, INHERITED, FILE_ALL_ACCESS, me)),
        ),
        ("two entries", false, dacl(&[mine.clone(), mine.clone()])),
        ("empty", false, dacl(&[])),
        (
            "entry past ACL end",
            false,
            one(declaring(mine.clone(), size + 4)),
        ),
        ("entry has no header", false, with_u16(dacl(&[]), 4, 1)),
        // The declared ACL size runs 64 bytes past the buffer that holds it.
        (
            "ACL larger than its buffer",
            false,
            with_u16(one(mine.clone()), 2, 8 + size + 64),
        ),
        (
            "ACL size below its header",
            false,
            with_u16(one(mine), 2, 4),
        ),
    ];
    let mut wrong = Vec::new();
    for (name, accept, acl) in cases {
        let mut buffer = descriptor(me, &acl);
        // Slack past the descriptor keeps a reader without bounds inside
        // this allocation.
        let held = buffer.len();
        buffer.resize(held + 32, 0);
        let result =
            verify_private_user_acl(Path::new("staging"), &mut buffer[..held], token.as_psid());
        if result.is_ok() != accept {
            wrong.push(name);
        }
    }
    assert!(wrong.is_empty(), "wrong decisions: {wrong:?}");
}

#[test]
fn private_staging_dir_receives_user_only_protected_dacl() {
    let dir = tempfile::tempdir().unwrap();
    harden_and_verify_private_dir(dir.path()).unwrap();
    verify_existing_private_dir(dir.path()).unwrap();
    let child = dir.path().join("child.mp4");
    std::fs::write(&child, b"ok").unwrap();
    assert!(child.is_file());
}

/// `icacls /setowner`: true when the owner was changed.
fn set_owner(path: &Path, account: &str) -> bool {
    std::process::Command::new("icacls")
        .arg(path)
        .args(["/setowner", account])
        .output()
        .is_ok_and(|out| out.status.success())
}

fn current_user_owns_dir(path: &Path) -> bool {
    let user = TokenSid::user().unwrap();
    let dir = open_dir_handle_no_follow(path, READ_CONTROL | FILE_READ_ATTRIBUTES).unwrap();
    let descriptor =
        read_security_descriptor(dir.as_raw_handle().cast(), OWNER_SECURITY_INFORMATION).unwrap();
    descriptor_owner_is(&descriptor, user.as_psid()).unwrap()
}

#[test]
fn windows_interrupted_recovery_can_secure_owned_staging_with_modify_access() {
    let dir = tempfile::tempdir().unwrap();
    let account = std::process::Command::new("whoami").output().unwrap();
    assert!(account.status.success());
    let account = String::from_utf8(account.stdout).unwrap();
    let account = account.trim();
    // A standard account can already own this folder while Windows denies
    // an explicit owner change. Elevated sessions may default to Administrators.
    if !current_user_owns_dir(dir.path()) {
        assert!(set_owner(dir.path(), account), "set the fixture owner");
    }
    let grant = format!("{account}:(OI)(CI)(M)");
    let restricted = std::process::Command::new("icacls")
        .arg(dir.path())
        .args(["/inheritance:r", "/grant:r", &grant])
        .output()
        .unwrap();
    assert!(
        restricted.status.success(),
        "set Modify rights on staging: {}",
        String::from_utf8_lossy(&restricted.stdout)
    );

    assert!(
        current_user_owns_dir(dir.path()),
        "verify the fixture owner"
    );
    harden_and_verify_private_dir(dir.path()).unwrap();
    verify_existing_private_dir(dir.path()).unwrap();
    let child = dir.path().join("child.mp4");
    std::fs::write(&child, b"recording").unwrap();
    assert_eq!(std::fs::read(child).unwrap(), b"recording");
}

#[test]
fn only_a_plain_file_owned_by_this_user_counts_as_owned() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("mine.tmp");
    std::fs::write(&file, b"ok").unwrap();
    // An elevated shell owns new files as Administrators: hand it to this user
    // (already the owner in an ordinary session, where this may fail).
    let user = std::env::var("USERNAME").unwrap_or_default();
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    let _ = set_owner(&file, &format!("{domain}\\{user}"));
    let _ = set_owner(&file, &user);
    assert!(file_is_owned_by_current_user(&file));
    assert!(!file_is_owned_by_current_user(&dir.path().join("missing")));
    assert!(!file_is_owned_by_current_user(dir.path()));
    // Another account's file is not owned; skipped where an owner cannot be handed over.
    if set_owner(&file, "NT AUTHORITY\\SYSTEM") {
        assert!(!file_is_owned_by_current_user(&file));
    } else {
        eprintln!("NOT RUN: cannot hand a file to another account here");
    }
}

#[test]
fn file_created_with_process_default_owner_counts_as_owned() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("default_owner.tmp");
    std::fs::write(&file, b"ok").unwrap();
    assert!(
        file_is_owned_by_current_user(&file),
        "file created in this session (TokenUser or TokenOwner) must count as owned without icacls handover"
    );
}
