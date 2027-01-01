//! A host without the `jupyter-server` feature: no notebook runs on a Jupyter Server.

use std::sync::Arc;

use kubiq_notebook::wire::JupyterMessage;
use kubiq_proto::messages::Secret;
use kubiq_proto::notebook::ServerKernel;

use super::kernel::{Channel, Kernel, Tagged};

const NONE: &str = "This host connects to no Jupyter Server";

pub enum Api {}

pub enum Link {}

pub fn normalise(_address: &str) -> Result<String, String> {
    Err(NONE.into())
}

impl Api {
    pub fn new(_address: &str, _token: Option<Secret>) -> Result<Api, String> {
        Err(NONE.into())
    }

    pub fn host(&self) -> String {
        match *self {}
    }

    pub fn url(&self) -> &str {
        match *self {}
    }

    pub fn kernels(&self) -> Result<Vec<ServerKernel>, String> {
        match *self {}
    }
}

impl Link {
    pub fn send(&self, _channel: Channel, _msg: &JupyterMessage) -> Result<(), String> {
        match *self {}
    }

    pub fn interrupt(&self) {
        match *self {}
    }
}

pub fn start(
    api: Arc<Api>,
    _name: &str,
    _tag: u64,
    _events: flume::Sender<Tagged>,
) -> Result<Kernel, String> {
    match *api {}
}
