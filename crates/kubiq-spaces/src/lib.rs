//! The engine of spaces: programs in TypeScript that build their own interface inside Kubiq.
//!
//! A leaf crate. It names no Kubiq crate and no GPUI. The modules above the line are plain data and
//! pure functions, which both halves of Kubiq use. The ones behind the feature `engine` do the I/O:
//! the QuickJS runtime, the powers, the pages, the packages. Only the host turns it on.

pub mod api;
pub mod canvas;
pub mod canvas_layout;
pub mod editor;
pub mod links;
pub mod grants;
pub mod html_stats;
pub mod limits;
pub mod manifest;
pub mod manifest_edit;
pub mod mirror;
pub mod nsh;
pub mod paths;
pub mod permissions;
pub mod proto;
pub mod scopes;
pub mod template;
pub mod tools;
pub mod work;

#[cfg(feature = "engine")]
pub mod agent_runs;
#[cfg(feature = "engine")]
pub mod assets;
#[cfg(feature = "engine")]
pub mod bundle;
#[cfg(feature = "engine")]
pub mod channel;
#[cfg(feature = "engine")]
pub mod connections;
#[cfg(feature = "engine")]
pub mod dialogs;
#[cfg(feature = "engine")]
pub mod host;
#[cfg(feature = "engine")]
pub mod html;
#[cfg(feature = "engine")]
pub mod instances;
#[cfg(feature = "engine")]
pub mod oidc;
#[cfg(feature = "engine")]
pub mod package;
#[cfg(feature = "engine")]
pub mod picks;
#[cfg(feature = "engine")]
pub mod powers;
#[cfg(feature = "engine")]
pub mod process;
#[cfg(feature = "engine")]
pub mod programs;
#[cfg(feature = "engine")]
pub mod remote;
#[cfg(feature = "engine")]
pub mod runtime;
#[cfg(feature = "engine")]
pub mod secrets;
#[cfg(feature = "engine")]
pub mod services;
#[cfg(feature = "engine")]
pub mod shell;
#[cfg(feature = "engine")]
pub mod signing;
#[cfg(feature = "engine")]
pub mod testing;
#[cfg(feature = "engine")]
pub mod wire;
#[cfg(feature = "engine")]
pub mod workbench;
#[cfg(feature = "engine")]
pub mod worker;
#[cfg(feature = "engine")]
pub mod workshop;
