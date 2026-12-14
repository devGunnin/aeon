//! Agora: one orchestrator the operator talks to, a work queue, long-term memory.

pub mod api;
mod bus;
pub mod chat;
pub mod cli;
pub mod context;
pub mod daemon;
pub mod diff;
pub mod items;
pub mod log;
pub mod memory;
pub mod model;
pub mod new_file;
pub mod orchestrator;
pub mod origin;
pub mod planner;
pub mod pneuma;
pub mod profile;
pub mod quota;
pub mod redact;
pub mod shell;
pub mod ship;
pub mod store;
mod summary;
mod usage;
pub mod web;
pub mod worker;
mod worktree;
