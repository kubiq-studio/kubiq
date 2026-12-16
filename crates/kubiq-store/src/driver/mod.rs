//! The base drivers (`drivers` feature): S3 and compatible, Azure Blob Storage, SFTP. Each one is
//! a [`DriverSpec`] and a [`Factory`]. The host registers [`base`], and an edition can add its own.
//!
//! The HTTP drivers speak REST through `ureq`, blocking, with no async runtime. A PUT reads its
//! source into memory first, up to 256 MiB: there is no multipart or block upload.

mod common;

pub mod azure;
pub mod s3;
pub mod sftp;

use crate::cred::Credential;
use crate::model::{ObjectStore, Result, StoreError};
use crate::spec::{DriverSpec, Params};

/// Opens a connection from its field values and the credential the host resolved.
pub type Factory = fn(&Params, Credential) -> Result<Box<dyn ObjectStore>>;

/// The base drivers, each with its factory.
pub fn base() -> Vec<(DriverSpec, Factory)> {
    vec![
        (s3::spec(), s3::connect as Factory),
        (azure::spec(), azure::connect as Factory),
        (sftp::spec(), sftp::connect as Factory),
    ]
}

/// The base drivers' specs.
pub fn specs() -> Vec<DriverSpec> {
    base().into_iter().map(|(s, _)| s).collect()
}

/// Opens a connection with the base driver `driver`.
pub fn connect(driver: &str, params: &Params, cred: Credential) -> Result<Box<dyn ObjectStore>> {
    let (_, factory) = base()
        .into_iter()
        .find(|(s, _)| s.id == driver)
        .ok_or_else(|| StoreError::Config(format!("no driver {driver}")))?;
    factory(params, cred)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_are_consistent() {
        let specs = specs();
        let ids: Vec<&str> = specs.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, [s3::ID, azure::ID, sftp::ID]);
        for s in &specs {
            assert!(!s.auth.is_empty(), "{} has no auth option", s.id);
        }
        assert!(matches!(
            connect("kubiq.nope", &Params::new(), Credential::None),
            Err(StoreError::Config(_))
        ));
    }

    #[test]
    fn s3_and_azure_refuse_a_transport_credential() {
        let mut p = Params::new();
        p.insert("account".into(), "acct".into());
        let t = || crate::cred::Transport {
            reader: Box::new(std::io::empty()),
            writer: Box::new(std::io::sink()),
            guard: Box::new(()),
        };
        assert!(matches!(
            connect(s3::ID, &p, Credential::Transport(t())),
            Err(StoreError::Config(_))
        ));
        assert!(matches!(
            connect(azure::ID, &p, Credential::Transport(t())),
            Err(StoreError::Config(_))
        ));
    }
}
