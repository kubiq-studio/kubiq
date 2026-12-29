//! Spaces: small applications that a TypeScript program builds out of forms, canvases and pages.
//!
//! The host runs the program and this folder draws what it sends. The rail mode Spaces draws
//! one [`shell::Shell`] for each window, and a space that runs is a tab in the docks ([`docks`]). A
//! space is written in the IDE, as any other project.

pub mod agent;
pub mod canvas;
pub mod checks;
pub mod code;
pub mod dev;
pub mod docks;
pub mod element;
pub mod front;
pub mod html;
pub mod hub;
pub mod kit;
pub mod library;
pub mod limits;
pub mod manifest;
pub mod metrics;
pub mod nsh;
pub mod overlay;
pub mod panels;
pub mod pick;
pub mod setup;
pub mod step;
pub mod places;
pub mod results;
pub mod running;
pub mod settings;
pub mod shell;
pub mod stats;
pub mod surface;
pub mod tone;
pub mod tsx;
pub mod view;
