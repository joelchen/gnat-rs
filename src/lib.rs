//! `gnat_rs`: Rust port of `galaxy-io/gnat`, a NATS JetStream TUI.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod clipboard;
pub mod command;
pub mod config;
pub mod eval;
pub mod logger;
pub mod nats;
pub mod ui;
