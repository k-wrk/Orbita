//! Orbita runtime, package manager and tooling as a library (the `ob` binary is a thin CLI).
//!
//! Everything lives in the library so it can be unit-tested, fuzzed and benchmarked.

// Style lints that the codebase accepts on purpose (large Lua-binding signatures).
#![allow(
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::enum_variant_names,
    clippy::needless_range_loop,
    clippy::match_like_matches_macro,
    clippy::explicit_counter_loop,
    clippy::unnecessary_sort_by
)]

pub mod agent_ignore;
pub mod agent_mode;
pub mod agent_skills;
pub mod bundler;
pub mod cli;
pub mod commands;
pub mod completions;
pub mod config;
pub mod config_check;
pub mod config_profile;
pub mod deprecation;
#[cfg(feature = "tui")]
pub mod dev_panel;
pub mod doc_contract;
pub mod docs_cli;
pub mod doctor;
pub mod error_fmt;
pub mod fetcher;
pub mod fmt_lint;
#[doc(hidden)]
pub mod fuzzing;
pub mod generator;
pub mod js_compiler;
pub mod lint_rules;
pub mod lockfile;
pub mod lsp;
pub mod luax;
pub mod manifest;
pub mod migration_lock;
pub mod migrations;
pub mod permissions;
pub mod pkg_cache;
pub mod queue_config;
pub mod repl;
pub mod runner;
pub mod runtime;
pub mod schema_diff;
pub mod spec;
pub mod style;
pub mod tailwind;
pub mod template;
pub mod test_isolation;
pub mod test_runner;
pub mod toolchain;
pub mod watch;
