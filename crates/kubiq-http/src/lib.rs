//! The HTTP request engine behind the API lens: OpenCollection files, variables, secrets, curl.
//!
//! - `model` — one request, folder, collection and environment, as Kubiq reads them
//! - `read` — OpenCollection YAML into the model; never fails on a key it does not know
//! - `edit` — one change to a file's text; every block it does not touch stays byte for byte
//! - `resolve` — `{{name}}` substitution over layers, into the request that leaves
//! - `mask` — secret values and their encoded forms, replaced in a text
//! - `curl` — a curl command into a request, and back
//! - `client` (feature `client`) — the blocking client, its redirects and its limits
//!
//! Everything but `client` is pure: no file, no clock, no network. The interface links the pure
//! half to draw and edit a request; only the host turns `client` on.

pub mod curl;
pub mod edit;
mod emit;
pub mod mask;
pub mod model;
pub mod read;
pub mod resolve;
mod scan;
mod shape;

#[cfg(feature = "client")]
pub mod client;

/// The OpenCollection version Kubiq writes in a new `opencollection.yml`.
pub const OPENCOLLECTION_VERSION: &str = "1.0.0";

/// The file that makes a folder a collection.
pub const COLLECTION_FILE: &str = "opencollection.yml";
/// The file that holds a folder's name and defaults.
pub const FOLDER_FILE: &str = "folder.yml";
/// The folder of a collection's environments.
pub const ENVIRONMENTS_DIR: &str = "environments";
