//! rust-links: a short-link and UTM redirector that keeps its data in local files.

pub mod form;
pub mod store;
pub mod utm;

#[cfg(test)]
mod testdir;
