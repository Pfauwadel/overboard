//! How Overboard fits in the system: its data, its single instance, starting with the session, its files, its updates.

pub mod app_info;
pub mod autostart;
pub mod file_association;
#[cfg(windows)]
pub mod registry;
pub mod single_instance;
pub mod updates;
