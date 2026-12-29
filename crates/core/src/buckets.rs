//! Buckets opened inside the app instead of mounted as a drive, which is how Android shows them:
//! the saved list (`buckets.json`), their secret keys, and the clients that talk to them.

use crate::config::{validate_bucket, validate_name, validate_prefix, Connection};
use crate::error::{AppError, Result};
use crate::random_hex;
use crate::s3::S3Client;
use crate::secrets::SecretStore;
use crate::storage::Storage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const BUCKETS_FILE: &str = "buckets.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bucket {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub connection: Connection,
    pub bucket: String,
    /// Optional folder inside the bucket to use as the root.
    #[serde(default)]
    pub prefix: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BucketInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(flatten)]
    pub connection: Connection,
    /// `None` keeps the saved secret key (only possible when changing a bucket).
    #[serde(default)]
    pub secret_access_key: Option<String>,
    pub bucket: String,
    #[serde(default)]
    pub prefix: String,
}

#[derive(Default, Serialize, Deserialize)]
struct BucketsFile {
    version: u32,
    buckets: Vec<Bucket>,
}

pub struct Buckets {
    storage: Arc<dyn Storage>,
    secrets: Box<dyn SecretStore>,
    /// Held while the list is read, changed and written back.
    lock: Mutex<()>,
    /// Clients in use, so their connections are used again.
    clients: Mutex<HashMap<String, Arc<S3Client>>>,
}

fn secret_id(id: &str) -> String {
    format!("s3-{id}")
}

fn not_found() -> AppError {
    AppError::new("not_found", "the drive no longer exists")
}

impl Buckets {
    pub fn new(storage: Arc<dyn Storage>, secrets: Box<dyn SecretStore>) -> Self {
        Self { storage, secrets, lock: Mutex::new(()), clients: Mutex::default() }
    }

    pub fn list(&self) -> Result<Vec<Bucket>> {
        let Some(text) = self.storage.read(BUCKETS_FILE)? else { return Ok(Vec::new()) };
        let file: BucketsFile = serde_json::from_str(&text).map_err(|err| AppError::new("config_corrupt", err.to_string()))?;
        Ok(file.buckets)
    }

    fn save_all(&self, buckets: Vec<Bucket>) -> Result<()> {
        let text = serde_json::to_string(&BucketsFile { version: 1, buckets }).map_err(|err| AppError::new("io", err.to_string()))?;
        self.storage.write(BUCKETS_FILE, &text)
    }

    pub fn get(&self, id: &str) -> Result<Bucket> {
        self.list()?.into_iter().find(|bucket| bucket.id == id).ok_or_else(not_found)
    }

    /// The secret to use: the one just typed, or the saved one of the bucket being changed.
    fn secret(&self, typed: Option<&str>, id: Option<&str>) -> Result<String> {
        match (typed, id) {
            (Some(secret), _) if !secret.is_empty() => Ok(secret.to_string()),
            (_, Some(id)) => self.secrets.get(&secret_id(id)),
            _ => Err(AppError::invalid("secret key is required")),
        }
    }

    pub async fn names(&self, connection: &Connection, secret: Option<&str>, id: Option<&str>) -> Result<Vec<String>> {
        S3Client::new(connection, &self.secret(secret, id)?, "", "")?.list_buckets().await
    }

    pub async fn check(&self, connection: &Connection, secret: Option<&str>, id: Option<&str>, bucket: &str, prefix: &str) -> Result<()> {
        validate_bucket(bucket)?;
        validate_prefix(prefix)?;
        S3Client::new(connection, &self.secret(secret, id)?, bucket, prefix)?.check().await
    }

    pub fn save(&self, input: BucketInput) -> Result<Bucket> {
        let _guard = self.lock.lock().unwrap();
        let mut all = self.list()?;
        let index = match &input.id {
            Some(id) => Some(all.iter().position(|bucket| bucket.id == *id).ok_or_else(not_found)?),
            None => None,
        };
        let secret = input.secret_access_key.filter(|secret| !secret.is_empty());
        if index.is_none() && secret.is_none() {
            return Err(AppError::invalid("secret key is required"));
        }
        let bucket = Bucket {
            id: input.id.unwrap_or_else(|| format!("b{}", random_hex(6))),
            name: input.name,
            connection: input.connection,
            bucket: input.bucket,
            prefix: input.prefix,
        };
        validate_name(&bucket.name)?;
        bucket.connection.validate()?;
        validate_bucket(&bucket.bucket)?;
        validate_prefix(&bucket.prefix)?;
        if all.iter().any(|other| other.id != bucket.id && other.name.to_lowercase() == bucket.name.to_lowercase()) {
            return Err(AppError::new("name_taken", "another drive already has this name"));
        }
        if let Some(secret) = secret {
            self.secrets.set(&secret_id(&bucket.id), &secret)?;
        }
        match index {
            Some(index) => all[index] = bucket.clone(),
            None => all.push(bucket.clone()),
        }
        self.save_all(all)?;
        self.clients.lock().unwrap().remove(&bucket.id);
        Ok(bucket)
    }

    /// Forget a bucket and its secret key. Nothing in the bucket itself is touched.
    pub fn delete(&self, id: &str) -> Result<()> {
        let _guard = self.lock.lock().unwrap();
        let mut all = self.list()?;
        let before = all.len();
        all.retain(|bucket| bucket.id != id);
        if all.len() == before {
            return Err(not_found());
        }
        self.save_all(all)?;
        self.clients.lock().unwrap().remove(id);
        self.secrets.delete(&secret_id(id))
    }

    pub fn client(&self, id: &str) -> Result<Arc<S3Client>> {
        if let Some(client) = self.clients.lock().unwrap().get(id) {
            return Ok(client.clone());
        }
        let bucket = self.get(id)?;
        let client = Arc::new(S3Client::new(&bucket.connection, &self.secret(None, Some(id))?, &bucket.bucket, &bucket.prefix)?);
        self.clients.lock().unwrap().insert(id.to_string(), client.clone());
        Ok(client)
    }
}
