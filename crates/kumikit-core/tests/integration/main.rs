//! Consolidated integration test harness for `kumikit-core` (keeps link count low;
//! `footprint`, `exit_m0` and `exit_m1` stay separate because scripts/docs invoke them by
//! `--test` name).

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "../support/mod.rs"]
mod support;

mod authoring;
mod checkout_and_search;
mod cli;
mod client_api;
mod client_interface;
mod commands;
mod contracts_e2e;
#[cfg(unix)]
mod core_update;
mod defer;
mod dev_loop;
mod exit_m4;
mod exit_m5;
mod exit_m7;
mod fork_and_side;
mod gateway;
mod handoff;
mod host_v3;
mod http;
mod idle_exit;
mod permission_wording;
mod plugins;
mod programs;
mod proxy;
mod pty;
mod questions;
mod queue;
mod registry;
mod remote;
mod schedules;
mod settings;
#[cfg(unix)]
mod signals;
mod steer;
mod usage;
mod web;
