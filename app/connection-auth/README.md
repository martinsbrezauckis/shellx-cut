# Local connection credential storage

This crate owns two independent protected records for each canonical Cut data
folder: `cli` and `mcp`. A record contains a format version, generation and 32
bytes from the operating system random source. The token is stored directly in
Windows Credential Manager, the local login Keychain, or the desktop session's
persistent Secret Service collection. There is no file or alternate-backend
fallback. Windows persistence is local to this user on this computer; Windows
and Secret Service do not promise isolation from every process of that user.

`Profile` resolves `SHELLX_CUT_HOME` (otherwise the normal Cut state home), checks
private ownership and links, and hashes its canonical identity. A copied or moved
folder gets different protected item names. The credential remains in this OS
account's store and is never archived with projects or a data-folder copy.
`connection-v1/policy.json` contains only schema/profile and the last saved CLI
and MCP generations. It holds no enablement state and no token. The protected
record is authoritative; losing metadata does not revoke a saved token.

`ConnectionManager` creates, loads, regenerates or deletes one kind at a time.
Creation preserves an existing token. Regeneration saves and reads back one
complete replacement record before updating metadata or returning success.
Failure is explicit and never authorizes a fallback. A loaded record remains in
memory if the store later locks; engine/session revocation belongs to the caller.
A profile lock serializes local management operations.

Native operations run in a short-lived copy of the trusted host executable. The
host must call `run_worker_if_requested()` before logging/runtime initialization.
The worker uses inherited anonymous pipes, validates the selected profile and
exact item name, and has a five-second parent deadline (30 seconds on macOS for
system consent). Timeout kills and reaps the child. No secret is placed in
arguments, the environment or a management result; the private pipe carries the
record between trusted native processes. Secret types redact Debug and do not
implement Serialize. All returned errors are fixed, value-free enum variants.

Production Keychain access requires the signed installed Cut bundle, shell and
helper with their expected signing identity, and an item ACL naming both
executables. Unsigned test binaries use only their own explicitly named test
items and do not prove installed signed helper/update continuity. No broad
all-applications Keychain ACL or automatic unlock is used.

Local `cutd connection status`, `create cli|mcp`, `regenerate cli|mcp --confirm`
and `delete cli|mcp` commands return generation metadata only. They are native
management commands, not externally dispatched verbs. Connector admission,
intentional MCP setup delivery, session enrollment, and UI controls are separate
consumers of this seam. Reading cached status does not probe store availability.
