//! Native process command parsing, separate from engine startup.
use crate::{connection_cli, http};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// cutd — agent-native server; every surface routes through the same verb dispatcher.
#[derive(Parser)]
#[command(name = "cutd", version, about)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Command,
}
#[derive(Subcommand)]
pub(crate) enum Command {
    /// Manage this data folder's protected connection credential locally.
    Connection {
        #[command(subcommand)]
        command: connection_cli::NativeConnectionCommand,
    },
    /// Run the REST+WS+UI server (background-run friendly).
    Serve {
        /// Open this .cutproj directory at startup.
        #[arg(long)]
        project: Option<PathBuf>,
        /// Don't serve the UI bundle (API only). The API works headless
        /// regardless; this just skips the static-file mount.
        #[arg(long)]
        headless: bool,
        /// Bind address (loopback only by policy).
        #[arg(long, default_value = http::DEFAULT_ADDR)]
        addr: String,
        /// Path to the built UI bundle (default: ui/dist next to the repo,
        /// resolved relative to the executable's workspace in dev).
        #[arg(long)]
        ui_dist: Option<PathBuf>,
    },
    /// Run as an MCP server over stdio (newline-delimited JSON-RPC 2.0).
    /// Default: PROXIES every verb to the running `cutd serve` on
    /// 127.0.0.1:6161 (the single-state-holder contract — one state holder).
    Mcp {
        /// Open this .cutproj directory before serving tools (standalone
        /// mode only — in proxy mode the SERVER owns the project).
        #[arg(long)]
        project: Option<PathBuf>,
        /// Dispatch verbs in-process instead of proxying. Only legal when no
        /// server is running (refused otherwise to avoid split state).
        #[arg(long)]
        standalone: bool,
    },
    /// Dispatch one verb and print the result envelope (testing escape hatch).
    Verb {
        /// Verb name from schema/verbs.json, e.g. project.state
        name: String,
        /// Args as a JSON object string; defaults to {}.
        args: Option<String>,
        /// Open this .cutproj directory first.
        #[arg(long)]
        project: Option<PathBuf>,
        /// Dispatch in-process for isolated test harnesses instead of proxying
        /// to a running desktop server.
        #[arg(long)]
        standalone: bool,
    },
}
