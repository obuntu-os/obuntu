//! obuntu-ai-core: the Rust side of the Obuntu AI threads contract
//! (docs/AI-THREADS-API.md).
//!
//! Pure data + std only (no UI, no async runtime), so it can back both the
//! native `obuntu-ai-studio` front end and, later, Rust ports of backend
//! pieces that must keep printing exactly the same JSON.
//!
//! - [`model`]: threads, events, accounts, diffs (Serialize + Deserialize, tolerant).
//! - [`stream`]: the `obuntu-ai threads watch --jsonl` line reader.
//! - [`usage`]: `obuntu-ai-usage --json --paid` snapshot -> one chip per account.
//! - [`cli`]: spawns the backend commands and maps failures to plain-English errors.
//! - [`theme`]: the Obuntu palette (~/.config/obuntu/current/shell.json) and fonts.

pub mod cli;
pub mod model;
pub mod stream;
pub mod theme;
pub mod usage;

pub use model::*;
