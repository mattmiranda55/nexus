//! Nexus: a desktop console for Laravel apps written in PHP, Rust or Go.
//!
//! The backend is a Laravel for Rust application ([`app::configure`]); [`ui`] is its Rune window
//! and [`mcp`] the server that lets agents read logs and mail.

mod app;
pub mod config;
mod console;
pub mod mcp;
pub mod models;
pub mod paths;
pub mod services;
pub mod testing;
pub mod ui;

pub use app::{configure, configure_in, create};
