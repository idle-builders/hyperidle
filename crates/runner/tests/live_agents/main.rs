//! Tests that drive real, signed-in agent programs, each run by name. Apart from the database
//! tests, so that running every ignored test there never calls a model.

#[path = "../../../server/tests/support/heard.rs"]
mod heard;
#[path = "../support/live.rs"]
mod live_support;
#[path = "../support/mod.rs"]
mod support;

mod live;
mod live_actions;
mod live_process;
mod live_reply;
mod live_saving;
mod live_settings;
mod live_steer;
mod live_worker;
