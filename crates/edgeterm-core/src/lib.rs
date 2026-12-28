//! EdgeTerm core: everything the application does with sessions, protocols,
//! files, configuration and persistence. It has no dependency on any GUI
//! toolkit; the GPUI front end and tests drive it through
//! [`AppService`](app::AppService) and the [`EventSink`](session::EventSink)
//! boundary.

pub mod app;
pub mod error;
pub mod fonts;
pub mod fs_local;
pub mod graphics_compat;
pub mod host;
pub mod local_scope;
pub mod logging;
pub mod model;
#[cfg(any(target_os = "linux", all(test, unix)))]
pub mod nvidia_quirk;
pub mod session;
pub mod ssh_config;
pub mod store;
pub mod transfer_access;
pub mod transfer_io;

#[cfg(test)]
mod tests;
