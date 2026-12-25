//! Spaces: small applications that a TypeScript program builds out of forms, canvases and pages.
//!
//! The host runs the program and this folder draws what it sends. Two rail modes share one
//! [`shell::Shell`] for each window: Spaces runs them, and the Space IDE has their source too.

pub mod agent;
pub mod canvas;
pub mod code;
pub mod dev;
pub mod docks;
pub mod editor;
pub mod element;
pub mod html;
pub mod hub;
pub mod kit;
pub mod library;
pub mod limits;
pub mod manifest;
pub mod metrics;
pub mod overlay;
pub mod panels;
pub mod results;
pub mod running;
pub mod settings;
pub mod shell;
pub mod stats;
pub mod surface;
pub mod tone;
pub mod view;
