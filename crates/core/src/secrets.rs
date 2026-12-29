//! Where secret access keys are kept: the OS keyring (Secret Service on Linux, Credential
//! Manager on Windows), one entry per drive id. Android has
//! neither; there they are encrypted in the app's database (`storage.rs`). An in-memory store exists
//! for tests.

use crate::error::{AppError, Result};
use std::collections::HashMap;
use std::sync::Mutex;

pub trait SecretStore: Send + Sync {
    fn get(&self, id: &str) -> Result<String>;
    fn set(&self, id: &str, secret: &str) -> Result<()>;
    /// Removing a secret that does not exist is not an error.
    fn delete(&self, id: &str) -> Result<()>;
}

#[cfg(not(target_os = "android"))]
pub struct KeyringStore {
    service: String,
}

#[cfg(not(target_os = "android"))]
impl KeyringStore {
    pub fn new() -> Self {
        Self { service: "awan-drive".into() }
    }

    fn entry(&self, id: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(&self.service, id).map_err(keyring_error)
    }
}

#[cfg(not(target_os = "android"))]
impl Default for KeyringStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_os = "android"))]
fn keyring_error(err: keyring::Error) -> AppError {
    AppError::new("keyring", err.to_string())
}

#[cfg(not(target_os = "android"))]
impl SecretStore for KeyringStore {
    fn get(&self, id: &str) -> Result<String> {
        match self.entry(id)?.get_password() {
            Ok(secret) => Ok(secret),
            Err(keyring::Error::NoEntry) => Err(AppError::new("secret_missing", "no saved secret key for this drive")),
            Err(err) => Err(keyring_error(err)),
        }
    }

    fn set(&self, id: &str, secret: &str) -> Result<()> {
        self.entry(id)?.set_password(secret).map_err(keyring_error)
    }

    fn delete(&self, id: &str) -> Result<()> {
        match self.entry(id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(keyring_error(err)),
        }
    }
}

#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<String, String>>,
}

impl SecretStore for MemoryStore {
    fn get(&self, id: &str) -> Result<String> {
        self.items
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::new("secret_missing", "no saved secret key for this drive"))
    }

    fn set(&self, id: &str, secret: &str) -> Result<()> {
        self.items.lock().unwrap().insert(id.to_string(), secret.to_string());
        Ok(())
    }

    fn delete(&self, id: &str) -> Result<()> {
        self.items.lock().unwrap().remove(id);
        Ok(())
    }
}
