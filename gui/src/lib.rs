//! A desktop remote for LG webOS TVs.

/// The app's name, as people see it.
pub const NAME: &str = "Armchair Remote";

mod about;
pub mod app;
mod cache;
mod images;
mod listings;
pub mod preview;
mod remote;
pub mod schedules;
mod setup;
mod timeline;
pub mod worker;
