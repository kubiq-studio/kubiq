//! The object-store drivers this build can open, by id (proposal §8).
//!
//! A host service registry, `tasksrc::Registry`'s shape: `register` substitutes by id, `remove`
//! drops a seeded entry, and `register` is the only way in. Always compiled, so an edition's
//! composition root names it whatever the features; without `data` it starts empty.

use kubiq_store::{Credential, DriverSpec, ObjectStore, Params};

/// Opens one connection from the form's values and the credential the host resolved. The same
/// type as `kubiq_store::driver::Factory`.
pub type Factory = fn(&Params, Credential) -> kubiq_store::Result<Box<dyn ObjectStore>>;

/// One registered driver: what the interface draws, and how the host opens it.
#[derive(Clone)]
pub struct DataDriver {
    pub spec: DriverSpec,
    pub factory: Factory,
}

/// The drivers, in registration order.
#[derive(Clone, Default)]
pub struct Registry {
    drivers: Vec<DataDriver>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// What this build ships: S3, Azure Blob and SFTP where `data` is compiled in, else nothing.
    pub fn with_defaults() -> Self {
        #[allow(unused_mut)]
        let mut registry = Self::new();
        #[cfg(feature = "data")]
        for (spec, factory) in kubiq_store::driver::base() {
            registry.register(DataDriver { spec, factory });
        }
        registry
    }

    /// Add one. A second registration under an id already held **replaces** it in place.
    pub fn register(&mut self, driver: DataDriver) {
        match self
            .drivers
            .iter_mut()
            .find(|d| d.spec.id == driver.spec.id)
        {
            Some(held) => *held = driver,
            None => self.drivers.push(driver),
        }
    }

    /// Drop one by id, and say whether there was one.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.drivers.len();
        self.drivers.retain(|d| d.spec.id != id);
        self.drivers.len() != before
    }

    pub fn get(&self, id: &str) -> Option<&DataDriver> {
        self.drivers.iter().find(|d| d.spec.id == id)
    }

    /// What `StoreDriversListed` answers with.
    pub fn specs(&self) -> Vec<DriverSpec> {
        self.drivers.iter().map(|d| d.spec.clone()).collect()
    }

    pub fn len(&self) -> usize {
        self.drivers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.drivers.is_empty()
    }
}
