//! rust-links: a short-link and UTM redirector that keeps its data in local files.

pub mod app;
pub mod form;
pub mod report;
pub mod server;
pub mod settings;
pub mod store;
pub mod time;
pub mod utm;

#[cfg(test)]
mod testdir;
