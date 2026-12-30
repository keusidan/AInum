//! AInum in the terminal.
//!
//! The pure core (conversation shape, providers, secrets, permissions, prompts, compaction,
//! delegation, plan graphs, agents, the settings schema) lives in the shared `arce_base` crate
//! (`keusidan/arce.ai-base`). It is re-exported here so the rest of the CLI keeps using
//! `crate::llm`, `crate::secrets`, and the like.

pub use arce_base::{agents, clip_middle, compaction, delegation, llm, plan_graph, prompt, provider, segmenter, settings_spec};

pub mod app;
pub mod app_server;
pub mod cli;
pub mod clip;
pub mod controller;
pub mod effort;
pub mod hooks;
pub mod markdown;
pub mod mcp;
pub mod notify;
pub mod on_demand;
pub mod permissions;
pub mod repl;
pub mod reply_log;
pub mod rpc_ui;
pub mod runner;
pub mod saved_rules;
pub mod secrets;
pub mod self_update;
pub mod session;
pub mod session_files;
pub mod settings;
pub mod settings_text;
pub mod share;
pub mod theme;
pub mod tools;
pub mod tui;
pub mod turns;
pub mod ui;
pub mod update_check;
