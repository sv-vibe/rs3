//! What the app decides about the folder a thread works in: branches, worktrees, git actions,
//! project scripts and paths. Pure. Ports of the product's TypeScript, named after their
//! originals; `conformance/workspace.mjs` makes the cases `tests.rs` compares them on.
pub mod branches;
pub mod git;
pub mod paths;
pub mod relations;
pub mod repositories;
pub mod scripts;
#[cfg(test)]
mod tests;
