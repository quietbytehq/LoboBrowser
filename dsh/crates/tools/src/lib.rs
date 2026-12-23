//! Tools that let the Lobster agent work on the user's computer, within
//! limits the user sets:
//!
//! - [`machine`]: list, read, search and write files, but only inside the
//!   folders the user shared, never in secret places (SSH keys, keyrings,
//!   browser profiles, `.env` files…), and only as far as the chosen access
//!   level allows.
//! - [`sandbox`]: run shell commands inside bubblewrap, where only the shared
//!   folders exist and there is no network.
//! - [`mcp`]: talk to MCP servers the user added (for example REA), over stdio.
//!
//! DSH enforces all of this itself; the browser only shows the approval cards.

pub mod machine;
pub mod mcp;
pub mod sandbox;
