//! Publishing the Riffra screen to the user's other devices.

mod failure;
mod manager;
mod state;
mod store;
mod tailscale;
mod web_process;

pub(crate) mod commands;

pub(crate) use manager::BrowserAccessManager;
pub(crate) use state::{BrowserAccessMode, BrowserAccessState};
