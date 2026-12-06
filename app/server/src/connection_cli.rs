//! Local native authority commands. Never registered as external verbs/tools.
use clap::{Subcommand, ValueEnum};
use cut_connection_auth::{
    ConnectionManager, ManagementAction, NativeStore, Profile, SecretKind, StoreError,
    StoreNamespace, SystemRandom,
};

#[derive(Clone, Copy, ValueEnum)]
pub enum TokenKind {
    Cli,
    Mcp,
}
impl From<TokenKind> for SecretKind {
    fn from(kind: TokenKind) -> Self {
        match kind {
            TokenKind::Cli => Self::Cli,
            TokenKind::Mcp => Self::Mcp,
        }
    }
}

#[derive(Clone, Copy, Subcommand)]
pub enum NativeConnectionCommand {
    /// Show saved nonsecret generation metadata for this data folder.
    Status,
    /// Create a protected token if missing; an existing token is preserved.
    Create {
        #[arg(value_enum)]
        kind: TokenKind,
    },
    /// Replace one protected token; saved copies of that token stop working.
    Regenerate {
        #[arg(value_enum)]
        kind: TokenKind,
        /// Confirm that saved copies of this token will stop working.
        #[arg(long)]
        confirm: bool,
    },
    /// Delete one protected token for this data folder only.
    Delete {
        #[arg(value_enum)]
        kind: TokenKind,
    },
}

pub fn run(command: NativeConnectionCommand) -> anyhow::Result<()> {
    if matches!(
        command,
        NativeConnectionCommand::Regenerate { confirm: false, .. }
    ) {
        print_error(StoreError::Denied, Some("Regenerating invalidates saved token copies. Run connection regenerate cli|mcp --confirm to continue."));
        return Err(anyhow::anyhow!(
            "Connection token regeneration needs confirmation."
        ));
    }
    let action = match command {
        NativeConnectionCommand::Status => ManagementAction::Status,
        NativeConnectionCommand::Create { kind } => ManagementAction::Create(kind.into()),
        NativeConnectionCommand::Regenerate { kind, .. } => ManagementAction::Rotate(kind.into()),
        NativeConnectionCommand::Delete { kind } => ManagementAction::Delete(kind.into()),
    };
    let result = (|| {
        let home = Profile::state_home()?;
        let profile = Profile::open(&home, StoreNamespace::from_environment()?)?;
        ConnectionManager::new(
            profile,
            NativeStore::current_executable(start_worker)?,
            SystemRandom,
        )
        .manage(action)
    })();
    match result {
        Ok(status) => println!("{}", serde_json::to_string(&status)?),
        Err(error) => {
            print_error(error, None);
            return Err(anyhow::anyhow!("{}", error));
        }
    }
    Ok(())
}

/// Start the credential worker under the engine's start lock.
#[allow(clippy::disallowed_methods)]
fn start_worker(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    cut_media::process_start::exclusive(|| command.spawn())
}

fn print_error(error: StoreError, action: Option<&str>) {
    println!(
        "{}",
        serde_json::json!({"ok":false,"code":error,"message":error.message(),
        "cause":error,"suggested_action":action.unwrap_or(error.suggested_action())})
    );
}
