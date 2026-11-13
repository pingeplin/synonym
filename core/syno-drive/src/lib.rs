//! Synology Drive client over DSM `entry.cgi` (spec 2611.0004).

mod api_info;
mod auth;
mod client;
mod clock;
mod config;
mod download;
mod error;
mod files;
mod login;
mod quota;
pub mod raw;
mod tasks;
mod transport;
mod upload;

pub use auth::Session;
pub use client::DriveClient;
pub use clock::{Clock, SystemClock};
pub use config::DriveConfig;
pub use files::MY_DRIVE_NAME;
pub use login::{Credentials, DEFAULT_DEVICE_NAME, DeviceToken};
pub use transport::{Channels, Transport};
