//! The runner's integration tests against PostgreSQL as one program, linked once.

#[path = "../../../server/tests/support/heard.rs"]
mod heard;
#[path = "../support/mod.rs"]
mod support;

mod action_bridge;
mod folder;
mod inbox;
mod ownership;
mod process;
mod queue;
mod relay;
mod replay;
mod sessions;
mod spaces;
