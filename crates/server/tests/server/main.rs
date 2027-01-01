//! The server's integration tests as one program, so that a change to the server links it once.
//! `plugin_sources` is a program of its own: it counts the temporary folders its process leaves.

#[path = "../support/heard.rs"]
mod heard;
#[path = "../support/sockets.rs"]
mod sockets;
#[path = "../support/mod.rs"]
mod support;
#[path = "../support/terminate.rs"]
mod terminate;

mod adjust_thread;
mod cleanup;
mod conversations;
mod copies;
mod delivery;
mod directory;
mod document_edit;
mod document_typing;
mod documents;
mod events;
mod find;
mod health;
mod huddle_signals;
mod huddles;
mod install;
mod join;
mod live;
mod messages;
mod notices;
mod plugins;
mod presence;
mod profile;
mod reads;
mod report;
mod requests;
mod rollups;
mod runtime;
mod send;
mod sessions;
mod signals;
mod start;
mod startup;
mod stop;
mod task_edit;
mod tasks;
mod update;
mod updates;
mod user_edit;
mod workflow_edit;
mod workflows;
mod write_receipts;
mod writes;
