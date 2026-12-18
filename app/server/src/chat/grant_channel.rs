//! One-use local delivery of a restricted Agent Chat session to Cut's MCP child.
//! The locator holds no token or external authority. Another same-user process
//! can race the intended child for this one-use restricted grant; the server
//! enforces Chat's subset and the turn lease regardless of which child reads it.

use std::path::Path;
use std::time::Duration;
#[cfg(unix)]
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;

pub const LOCATOR_ENV: &str = "SHELLX_CUT_CHAT_GRANT_CHANNEL";
// Match the maximum Agent Chat turn deadline; Drop aborts earlier on every
// exit path. Providers may defer MCP startup until the first tool call.
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(600);
const GRANT_BYTES: usize = 64;

pub struct ChatGrantChannel {
    locator: String,
    task: tokio::task::JoinHandle<()>,
    #[cfg(unix)]
    _socket_dir: Option<tempfile::TempDir>,
}

impl ChatGrantChannel {
    pub fn locator(&self) -> &str {
        &self.locator
    }

    /// The caller retains the issuing lease for the entire turn. Dropping this
    /// channel stops delivery; dropping the lease revokes any delivered grant.
    pub async fn bind(workspace: &Path, credential: &str) -> Result<Self, String> {
        if credential.len() != GRANT_BYTES
            || !credential.as_bytes().iter().all(u8::is_ascii_hexdigit)
        {
            return Err("the private Chat grant has an invalid shape".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = std::fs::symlink_metadata(workspace)
                .map_err(|error| format!("could not check the private Chat workspace: {error}"))?;
            if !metadata.file_type().is_dir() || metadata.permissions().mode() & 0o077 != 0 {
                return Err("the private Chat workspace is accessible to another user".into());
            }
            let mut path = workspace.join("grant.sock");
            // Darwin has 104 bytes including the terminator. Keep the provider's
            // workspace where requested and shorten only the socket address.
            let socket_dir =
                if path.as_os_str().as_encoded_bytes().len() >= 104 || path.to_str().is_none() {
                    let dir = tempfile::Builder::new()
                        .prefix("cut-chat-")
                        .permissions(std::fs::Permissions::from_mode(0o700))
                        .tempdir_in("/tmp")
                        .map_err(|error| {
                            format!("could not create private Chat socket folder: {error}")
                        })?;
                    path = dir.path().join("grant.sock");
                    Some(dir)
                } else {
                    None
                };
            let listener = tokio::net::UnixListener::bind(&path)
                .map_err(|error| format!("could not open the private Chat channel: {error}"))?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(|error| format!("could not protect the private Chat channel: {error}"))?;
            let bytes = credential.as_bytes().to_vec();
            let task = tokio::spawn(async move {
                let accepted = tokio::time::timeout(DELIVERY_TIMEOUT, listener.accept()).await;
                if let Ok(Ok((mut stream, _))) = accepted {
                    let _ = tokio::time::timeout(Duration::from_secs(2), stream.write_all(&bytes))
                        .await;
                    let _ = stream.shutdown().await;
                }
            });
            Ok(Self {
                locator: path.to_string_lossy().into_owned(),
                _socket_dir: socket_dir,
                task,
            })
        }
        #[cfg(windows)]
        {
            let _ = workspace;
            let (locator, listener) = super::grant_channel_windows::bind()?;
            let bytes = credential.as_bytes().to_vec();
            let task = tokio::spawn(async move {
                let accepted = tokio::time::timeout(DELIVERY_TIMEOUT, listener.connect()).await;
                if matches!(accepted, Ok(Ok(()))) {
                    let mut listener = listener;
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), listener.write_all(&bytes))
                            .await;
                    let _ = tokio::time::timeout(Duration::from_secs(2), listener.flush()).await;
                }
            });
            Ok(Self { locator, task })
        }
    }
}

impl Drop for ChatGrantChannel {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A Chat-marked MCP process must obtain its restricted grant before it lists
/// or calls tools. Channel failure cannot select the normal external route.
pub async fn receive() -> Result<String, String> {
    let locator = std::env::var(LOCATOR_ENV)
        .map_err(|_| "Agent Chat's private connection is missing".to_string())?;
    let mut bytes = [0_u8; GRANT_BYTES];
    #[cfg(unix)]
    {
        let mut stream = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::UnixStream::connect(&locator),
        )
        .await
        .map_err(|_| "Agent Chat's private connection timed out".to_string())?
        .map_err(|_| "Agent Chat's private connection is unavailable".to_string())?;
        tokio::time::timeout(Duration::from_secs(2), stream.read_exact(&mut bytes))
            .await
            .map_err(|_| "Agent Chat's private grant timed out".to_string())?
            .map_err(|_| "Agent Chat's private grant could not be read".to_string())?;
        let mut extra = [0_u8; 1];
        let end = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut extra))
            .await
            .map_err(|_| "Agent Chat's private grant did not close".to_string())?
            .map_err(|_| "Agent Chat's private grant did not close".to_string())?;
        if end != 0 {
            return Err("Agent Chat's private grant had extra data".into());
        }
    }
    #[cfg(windows)]
    {
        super::grant_channel_windows::receive(&locator, &mut bytes).await?;
    }
    if !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err("Agent Chat's private grant is malformed".into());
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| "Agent Chat's private grant is malformed".into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn long_chat_workspace_uses_a_private_short_lived_socket() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("ā".repeat(60));
        std::fs::create_dir(&workspace).unwrap();
        let mode = |value| std::fs::Permissions::from_mode(value);
        let fake = "a".repeat(GRANT_BYTES);
        std::fs::set_permissions(&workspace, mode(0o755)).unwrap();
        assert!(ChatGrantChannel::bind(&workspace, &fake).await.is_err());
        std::fs::set_permissions(&workspace, mode(0o700)).unwrap();
        let channel = ChatGrantChannel::bind(&workspace, &fake).await.unwrap();
        let socket = Path::new(channel.locator()).to_owned();
        assert!(channel.locator().len() < 104);
        let parent = socket.parent().unwrap();
        assert_eq!(
            std::fs::metadata(parent).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let mut client = tokio::net::UnixStream::connect(&socket).await.unwrap();
        let mut data = Vec::new();
        client.read_to_end(&mut data).await.unwrap();
        assert_eq!(data, fake.as_bytes());
        drop(channel);
        assert!(!parent.exists());
        assert!(workspace.is_dir());
    }
}
