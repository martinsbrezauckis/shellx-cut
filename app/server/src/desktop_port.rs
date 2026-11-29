//! Report a desktop-owned bind collision so its shell can choose another port.

#[derive(Debug)]
struct DesktopPortCollision;

impl std::fmt::Display for DesktopPortCollision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Local connection is busy; the desktop will try another.")
    }
}

impl std::error::Error for DesktopPortCollision {}

pub(crate) async fn bind(addr: &str) -> anyhow::Result<tokio::net::TcpListener> {
    match tokio::net::TcpListener::bind(addr).await {
        Err(error)
            if error.kind() == std::io::ErrorKind::AddrInUse
                && std::env::var_os("SHELLX_CUT_DESKTOP_PORT_RETRY").as_deref()
                    == Some(std::ffi::OsStr::new("1")) =>
        {
            Err(DesktopPortCollision.into())
        }
        result => result.map_err(Into::into),
    }
}

pub(crate) fn exit_after(result: anyhow::Result<()>) {
    if let Err(error) = result {
        eprintln!("Error: {error:?}");
        std::process::exit(if error.is::<DesktopPortCollision>() {
            75
        } else {
            1
        });
    }
}
