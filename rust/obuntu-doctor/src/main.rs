//! obuntu-doctor: Obuntu notices what goes wrong (a crash, a failed service, an error, a failed task), explains it
//! with known fixes first and a local AI second, and drafts a bug report for you to approve. Nothing is changed or
//! sent without your OK. See docs/OBUNTU-DOCTOR.md.  Run `obuntu-doctor --help`.
//!
//! Native replacement for the Python tool: ~2 MB idle instead of ~30 MB, and the CLI starts in milliseconds.

mod ai;
mod classify;
mod cli;
mod context;
mod daemon;
mod diagnose;
mod events;
mod fixes;
mod hooks;
mod redact;
mod report;
mod store;
mod util;

#[cfg(test)]
mod tests;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(cli::run_system(&args));
}
