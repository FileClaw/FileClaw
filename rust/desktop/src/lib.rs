//! FileClaw's desktop services over the session bus. Calls here block, so the
//! bridge makes them on worker threads, never on the GUI thread.

pub mod dbus;
pub mod inhibit;
pub mod notifications;
pub mod secrets;
