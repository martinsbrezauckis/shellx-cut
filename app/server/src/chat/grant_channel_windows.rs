//! Windows Chat grant pipe: one instance, local only, current-user DACL.

use std::io;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
use windows_sys::Win32::Foundation::{GENERIC_ALL, HANDLE};
use windows_sys::Win32::Security::{
    AddAccessAllowedAce, GetLengthSid, GetTokenInformation, InitializeAcl,
    InitializeSecurityDescriptor, SetSecurityDescriptorDacl, TokenUser, ACCESS_ALLOWED_ACE, ACL,
    ACL_REVISION, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

fn user_sid() -> io::Result<Vec<u64>> {
    let mut token: HANDLE = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut needed = 0u32;
    unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut needed) };
    if needed < size_of::<TOKEN_USER>() as u32 {
        return Err(io::Error::last_os_error());
    }
    let mut storage = vec![0_u64; (needed as usize).div_ceil(8)];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            storage.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(storage)
}

pub fn bind() -> Result<(String, NamedPipeServer), String> {
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random)
        .map_err(|_| "could not create the private Chat channel name".to_string())?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let name = format!(r"\\.\pipe\shellx-cut-chat-{suffix}");
    let sid_storage = user_sid()
        .map_err(|error| format!("could not identify the Chat channel owner: {error}"))?;
    let sid = unsafe { (*(sid_storage.as_ptr().cast::<TOKEN_USER>())).User.Sid };
    let sid_length = unsafe { GetLengthSid(sid) } as usize;
    if sid_length == 0 {
        return Err("the Chat channel owner is invalid".into());
    }
    let acl_size =
        size_of::<ACL>() + size_of::<ACCESS_ALLOWED_ACE>() - size_of::<u32>() + sid_length;
    let mut acl_storage = vec![0_u64; acl_size.div_ceil(8)];
    let acl = acl_storage.as_mut_ptr().cast::<ACL>();
    if unsafe { InitializeAcl(acl, acl_size as u32, ACL_REVISION) } == 0
        || unsafe { AddAccessAllowedAce(acl, ACL_REVISION, GENERIC_ALL, sid) } == 0
    {
        return Err(format!(
            "could not protect the Chat channel: {}",
            io::Error::last_os_error()
        ));
    }
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    if unsafe {
        InitializeSecurityDescriptor(
            (&mut descriptor as *mut SECURITY_DESCRIPTOR).cast(),
            SECURITY_DESCRIPTOR_REVISION,
        )
    } == 0
        || unsafe {
            SetSecurityDescriptorDacl(
                (&mut descriptor as *mut SECURITY_DESCRIPTOR).cast(),
                1,
                acl,
                0,
            )
        } == 0
    {
        return Err(format!(
            "could not protect the Chat channel: {}",
            io::Error::last_os_error()
        ));
    }
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: (&mut descriptor as *mut SECURITY_DESCRIPTOR).cast(),
        bInheritHandle: 0,
    };
    let mut options = ServerOptions::new();
    options
        .access_inbound(false)
        .access_outbound(true)
        .first_pipe_instance(true)
        .reject_remote_clients(true);
    let pipe = unsafe {
        options.create_with_security_attributes_raw(
            &name,
            (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
        )
    }
    .map_err(|error| format!("could not open the private Chat channel: {error}"))?;
    Ok((name, pipe))
}

pub async fn receive(locator: &str, bytes: &mut [u8; 64]) -> Result<(), String> {
    if !locator.starts_with(r"\\.\pipe\shellx-cut-chat-") {
        return Err("Agent Chat's private channel name is invalid".into());
    }
    let mut options = ClientOptions::new();
    options.read(true).write(false);
    let mut stream = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match options.open(locator) {
                Ok(stream) => return Ok(stream),
                Err(error) if error.raw_os_error() == Some(231) => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(error) => return Err(error),
            }
        }
    })
    .await
    .map_err(|_| "Agent Chat's private channel timed out".to_string())?
    .map_err(|_| "Agent Chat's private channel is unavailable".to_string())?;
    tokio::time::timeout(Duration::from_secs(2), stream.read_exact(bytes))
        .await
        .map_err(|_| "Agent Chat's private grant timed out".to_string())?
        .map_err(|_| "Agent Chat's private grant could not be read".to_string())?;
    let mut extra = [0_u8; 1];
    let end = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut extra))
        .await
        .map_err(|_| "Agent Chat's private grant did not close".to_string())?
        .or_else(|error| {
            if error.kind() == io::ErrorKind::BrokenPipe {
                Ok(0)
            } else {
                Err(error)
            }
        })
        .map_err(|_| "Agent Chat's private grant did not close".to_string())?;
    if end != 0 {
        return Err("Agent Chat's private grant had extra data".into());
    }
    Ok(())
}
