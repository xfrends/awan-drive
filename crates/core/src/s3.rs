//! A small S3 client, for browsing a bucket inside the app where rclone cannot run (Android).
//!
//! It signs requests with AWS Signature Version 4 and knows only what a file browser needs: list,
//! read, write (in parts when large), copy, delete. Paths are POSIX paths inside the drive's
//! root (`/` is the bucket, or the folder inside it the drive uses). S3 has no folders: one exists
//! while a key starts with its name, and an empty folder is an empty object called `name/`.

use crate::config::Connection;
use crate::error::{AppError, Result};
use crate::files::{remote_join, remote_parent, Entry, Listing};
use bytes::Bytes;
use reqwest::header::{HeaderMap, HeaderValue, CONTENT_LENGTH};
use reqwest::{Method, Response, StatusCode, Url};
use ring::{digest, hmac};
use rustls::{ClientConfig, RootCertStore};
use serde::Deserialize;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// Larger files are uploaded in parts of (at least) this size.
const PART_SIZE: u64 = 8 * 1024 * 1024;
const MAX_PARTS: u64 = 10_000;
/// The largest object S3 copies in one request, which is how things are renamed.
const MAX_COPY: u64 = 5 * 1024 * 1024 * 1024;
const TRIES: u32 = 3;
/// How often a running upload reports its progress and looks whether it was cancelled.
const TICK: Duration = Duration::from_millis(150);

pub struct S3Client {
    http: reqwest::Client,
    endpoint: Url,
    region: String,
    access_key: String,
    secret_key: String,
    bucket: String,
    /// The folder inside the bucket that is the root, without slashes around it; may be empty.
    prefix: String,
    path_style: bool,
}

/// Told how many more bytes moved; an error (the transfer was cancelled) stops the work.
pub type OnBytes<'a> = &'a mut (dyn FnMut(usize) -> Result<()> + Send);

/// An object below a folder, with its path relative to that folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub relative: String,
    pub size: u64,
    /// The marker of an empty folder.
    pub is_dir: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct ListResult {
    is_truncated: bool,
    next_continuation_token: Option<String>,
    encoding_type: Option<String>,
    contents: Vec<ObjectInfo>,
    common_prefixes: Vec<CommonPrefix>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct ObjectInfo {
    key: String,
    size: u64,
    last_modified: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct CommonPrefix {
    prefix: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct BucketsResult {
    buckets: BucketList,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct BucketList {
    bucket: Vec<BucketName>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct BucketName {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct UploadStarted {
    upload_id: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct ErrorResult {
    code: String,
    message: String,
}

fn parse<T: for<'de> Deserialize<'de>>(xml: &str) -> Result<T> {
    quick_xml::de::from_str(xml).map_err(|err| AppError::new("s3_failed", format!("unexpected answer: {err}")))
}

fn unreachable(err: reqwest::Error) -> AppError {
    // reqwest's own message leaves out the reason (no such host, refused, certificate).
    let mut text = err.to_string();
    let mut source = std::error::Error::source(&err);
    while let Some(inner) = source {
        text = inner.to_string();
        source = inner.source();
    }
    AppError::new("endpoint_unreachable", text)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn encode(text: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            b'/' if keep_slash => out.push('/'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Undo the `encoding-type=url` of a listing.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%').then(|| text.get(at + 1..at + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[at], escaped) {
            (_, Some(byte)) => {
                out.push(byte);
                at += 3;
            }
            (byte, None) => {
                out.push(if byte == b'+' { b' ' } else { byte });
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Days since 1970-01-01 to a calendar date, and back (Howard Hinnant's algorithms).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, doy - (153 * mp + 2) / 5 + 1)
}

fn days_of(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// `20261229T131415Z`.
fn amz_date(seconds: i64) -> String {
    let (year, month, day) = civil(seconds.div_euclid(86_400));
    let time = seconds.rem_euclid(86_400);
    format!("{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z", time / 3600, time / 60 % 60, time % 60)
}

/// Unix seconds of `2026-12-29T13:14:15.000Z`.
fn parse_time(text: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let days = days_of(number(0..4)?, number(5..7)?, number(8..10)?);
    Some(days * 86_400 + number(11..13)? * 3600 + number(14..16)? * 60 + number(17..19)?)
}

/// The region to sign for when the user gave none: some services put it in their address.
fn guess_region(host: &str) -> String {
    let parts: Vec<&str> = host.split('.').collect();
    match parts.as_slice() {
        ["s3", region, "backblazeb2" | "wasabisys", "com"] => region.to_string(),
        _ => "us-east-1".to_string(),
    }
}

#[allow(deprecated)] // ring, like the rest of the app
pub(crate) fn tls() -> ClientConfig {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("ring supports the default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth()
}

struct Request<'a> {
    method: Method,
    key: &'a str,
    query: Vec<(&'a str, String)>,
    headers: Vec<(&'static str, String)>,
    body: Bytes,
}

impl<'a> Request<'a> {
    fn new(method: Method, key: &'a str) -> Self {
        Self { method, key, query: Vec::new(), headers: Vec::new(), body: Bytes::new() }
    }
}

impl S3Client {
    /// `bucket` may be empty, for `list_buckets` only.
    pub fn new(connection: &Connection, secret: &str, bucket: &str, prefix: &str) -> Result<Self> {
        connection.validate()?;
        let address = match connection.endpoint.trim_end_matches('/') {
            "" if connection.region.is_empty() => "https://s3.amazonaws.com".to_string(),
            "" => format!("https://s3.{}.amazonaws.com", connection.region),
            endpoint => endpoint.to_string(),
        };
        let endpoint = Url::parse(&address).map_err(|err| AppError::invalid(format!("endpoint: {err}")))?;
        let host = endpoint.host_str().ok_or_else(|| AppError::invalid("endpoint has no host"))?.to_string();
        let region = if connection.region.is_empty() { guess_region(&host) } else { connection.region.clone() };
        // `bucket.127.0.0.1` is no address, and a certificate for `*.host` does not cover `a.b.host`.
        let is_ip = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok();
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            // A redirect would need another signature; it is reported as an error instead.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(unreachable)?;
        Ok(Self {
            http,
            endpoint,
            region,
            access_key: connection.access_key_id.clone(),
            secret_key: secret.to_string(),
            bucket: bucket.to_string(),
            prefix: prefix.trim_matches('/').to_string(),
            path_style: connection.force_path_style || is_ip || bucket.contains('.'),
        })
    }

    /// The object key of a path (`/a/b` -> `prefix/a/b`; the root is the prefix itself).
    fn key(&self, path: &str) -> String {
        let path = path.trim_matches('/');
        match (self.prefix.is_empty(), path.is_empty()) {
            (true, _) => path.to_string(),
            (false, true) => self.prefix.clone(),
            (false, false) => format!("{}/{path}", self.prefix),
        }
    }

    /// What every key inside a folder starts with; empty for a whole bucket.
    fn folder_key(&self, path: &str) -> String {
        let key = self.key(path);
        if key.is_empty() { key } else { key + "/" }
    }

    /// The address and `Authorization` of a request. The body is not part of the signature.
    fn sign(&self, request: &Request<'_>, now: i64) -> (Url, HeaderMap) {
        let mut host = self.endpoint.host_str().unwrap_or_default().to_string();
        let mut path = self.endpoint.path().trim_end_matches('/').to_string();
        if !self.bucket.is_empty() {
            if self.path_style {
                path = format!("{path}/{}", self.bucket);
            } else {
                host = format!("{}.{host}", self.bucket);
            }
        }
        path = format!("{path}/{}", encode(request.key, true));
        let mut query: Vec<String> = request.query.iter().map(|(name, value)| format!("{}={}", encode(name, false), encode(value, false))).collect();
        query.sort();
        let query = query.join("&");
        let authority = match self.endpoint.port() {
            Some(port) => format!("{host}:{port}"),
            None => host,
        };

        let date = amz_date(now);
        let day = &date[..8];
        let mut headers: Vec<(&str, String)> = vec![
            ("host", authority.clone()),
            ("x-amz-content-sha256", "UNSIGNED-PAYLOAD".into()),
            ("x-amz-date", date.clone()),
        ];
        headers.extend(request.headers.iter().cloned());
        headers.sort();
        let names = headers.iter().map(|(name, _)| *name).collect::<Vec<_>>().join(";");
        let lines: String = headers.iter().map(|(name, value)| format!("{name}:{value}\n")).collect();
        let canonical = format!("{}\n{path}\n{query}\n{lines}\n{names}\nUNSIGNED-PAYLOAD", request.method);
        let scope = format!("{day}/{}/s3/aws4_request", self.region);
        let to_sign = format!("AWS4-HMAC-SHA256\n{date}\n{scope}\n{}", hex(digest::digest(&digest::SHA256, canonical.as_bytes()).as_ref()));
        let mut key = format!("AWS4{}", self.secret_key).into_bytes();
        for part in [day, &self.region, "s3", "aws4_request"] {
            key = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &key), part.as_bytes()).as_ref().to_vec();
        }
        let signature = hex(hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &key), to_sign.as_bytes()).as_ref());

        let mut out = HeaderMap::new();
        let credential = format!("{}/{scope}", self.access_key);
        let authorization = format!("AWS4-HMAC-SHA256 Credential={credential}, SignedHeaders={names}, Signature={signature}");
        for (name, value) in headers.into_iter().filter(|(name, _)| *name != "host").chain([("authorization", authorization)]) {
            if let (Ok(name), Ok(value)) = (reqwest::header::HeaderName::try_from(name), HeaderValue::from_str(&value)) {
                out.insert(name, value);
            }
        }
        let address = format!("{}://{authority}{path}{}{query}", self.endpoint.scheme(), if query.is_empty() { "" } else { "?" });
        (Url::parse(&address).unwrap_or_else(|_| self.endpoint.clone()), out)
    }

    async fn send_once(&self, request: &Request<'_>, body: reqwest::Body) -> Result<Response> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_secs() as i64).unwrap_or(0);
        let (url, headers) = self.sign(request, now);
        let mut builder = self.http.request(request.method.clone(), url).headers(headers);
        if matches!(request.method, Method::PUT | Method::POST) {
            // Set by hand: a streamed body would otherwise go out in chunks, which S3 refuses.
            builder = builder.header(CONTENT_LENGTH, request.body.len()).body(body);
        }
        let response = builder.send().await.map_err(unreachable)?;
        if response.status().is_success() {
            return Ok(response);
        }
        Err(refused(response).await)
    }

    /// Send a request, again when the service or the connection stumbled.
    async fn send(&self, request: &Request<'_>) -> Result<Response> {
        let mut tries = 1;
        loop {
            match self.send_once(request, request.body.clone().into()).await {
                Err(err) if tries < TRIES && is_passing(&err) => {
                    tokio::time::sleep(Duration::from_millis(400 * u64::from(tries))).await;
                    tries += 1;
                }
                other => return other,
            }
        }
    }

    async fn text(&self, request: &Request<'_>) -> Result<String> {
        self.send(request).await?.text().await.map_err(unreachable)
    }

    /// Names of the buckets the key can see. `access_denied` means it only works for some bucket.
    pub async fn list_buckets(&self) -> Result<Vec<String>> {
        let found: BucketsResult = parse(&self.text(&Request::new(Method::GET, "")).await?)?;
        let mut names: Vec<String> = found.buckets.bucket.into_iter().map(|bucket| bucket.name).collect();
        names.sort();
        Ok(names)
    }

    async fn page(&self, prefix: &str, delimiter: bool, limit: u32, token: Option<String>) -> Result<ListResult> {
        let mut request = Request::new(Method::GET, "");
        request.query = vec![("list-type", "2".into()), ("encoding-type", "url".into()), ("max-keys", limit.to_string()), ("prefix", prefix.into())];
        if delimiter {
            request.query.push(("delimiter", "/".into()));
        }
        if let Some(token) = token {
            request.query.push(("continuation-token", token));
        }
        let mut page: ListResult = parse(&self.text(&request).await?)?;
        if page.encoding_type.as_deref() == Some("url") {
            page.contents.iter_mut().for_each(|object| object.key = decode(&object.key));
            page.common_prefixes.iter_mut().for_each(|common| common.prefix = decode(&common.prefix));
        }
        Ok(page)
    }

    async fn pages(&self, prefix: &str, delimiter: bool) -> Result<(Vec<ObjectInfo>, Vec<String>)> {
        let (mut objects, mut folders, mut token) = (Vec::new(), Vec::new(), None);
        loop {
            let page = self.page(prefix, delimiter, 1000, token.take()).await?;
            objects.extend(page.contents);
            folders.extend(page.common_prefixes.into_iter().map(|common| common.prefix));
            match page.next_continuation_token {
                Some(next) if page.is_truncated => token = Some(next),
                _ => return Ok((objects, folders)),
            }
        }
    }

    /// Whether the bucket can be opened with this key.
    pub async fn check(&self) -> Result<()> {
        self.page(&self.folder_key("/"), true, 1, None).await.map(|_| ())
    }

    pub async fn list(&self, path: &str) -> Result<Listing> {
        let path = format!("/{}", path.trim_matches('/'));
        let folder = self.folder_key(&path);
        let (objects, folders) = self.pages(&folder, true).await?;
        if objects.is_empty() && folders.is_empty() && path != "/" {
            return Err(AppError::new("remote_not_found", path));
        }
        let entry = |name: &str, is_dir: bool, size: u64, modified: Option<i64>| Entry {
            name: name.to_string(),
            path: remote_join(&path, name),
            is_dir,
            is_link: false,
            size,
            modified,
            permissions: None,
        };
        let mut entries: Vec<Entry> = folders
            .iter()
            .filter_map(|key| key.strip_prefix(&folder).map(|name| name.trim_end_matches('/')))
            .filter(|name| !name.is_empty())
            .map(|name| entry(name, true, 0, None))
            .collect();
        entries.extend(objects.iter().filter_map(|object| {
            let name = object.key.strip_prefix(&folder).filter(|name| !name.is_empty())?;
            Some(entry(name, false, object.size, parse_time(&object.last_modified)))
        }));
        Ok(Listing { parent: remote_parent(&path), path, entries })
    }

    /// The size of a file; `None` when there is no file (there may be a folder) at the path.
    pub async fn size(&self, path: &str) -> Result<Option<u64>> {
        Ok(self.file(path).await?.map(|(size, _)| size))
    }

    /// Size and time of the last change of a file, if there is one at the path.
    pub async fn file(&self, path: &str) -> Result<Option<(u64, Option<i64>)>> {
        let key = self.key(path);
        let page = self.page(&key, true, 1, None).await?;
        // The first key that starts with the name is the name itself, when it exists.
        Ok(page.contents.into_iter().find(|object| object.key == key).map(|object| (object.size, parse_time(&object.last_modified))))
    }

    /// Everything below a folder, at any depth.
    pub async fn walk(&self, path: &str) -> Result<Vec<Found>> {
        let folder = self.folder_key(path);
        let (objects, _) = self.pages(&folder, false).await?;
        Ok(objects
            .into_iter()
            .filter_map(|object| {
                let relative = object.key.strip_prefix(&folder)?;
                Some(Found { relative: relative.trim_end_matches('/').to_string(), size: object.size, is_dir: relative.is_empty() || relative.ends_with('/') })
            })
            .collect())
    }

    /// Create an empty folder.
    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.send(&Request::new(Method::PUT, &self.folder_key(path))).await.map(|_| ())
    }

    async fn delete_key(&self, key: &str) -> Result<()> {
        self.send(&Request::new(Method::DELETE, key)).await.map(|_| ())
    }

    /// Delete a file, or a folder with everything in it.
    pub async fn remove(&self, path: &str) -> Result<()> {
        if path.trim_matches('/').is_empty() {
            return Err(AppError::invalid("the whole drive cannot be deleted"));
        }
        if self.size(path).await?.is_some() {
            self.delete_key(&self.key(path)).await?;
            return Ok(());
        }
        let folder = self.folder_key(path);
        let (objects, _) = self.pages(&folder, false).await?;
        if objects.is_empty() {
            return Err(AppError::new("remote_not_found", path));
        }
        for object in objects {
            self.delete_key(&object.key).await?;
        }
        Ok(())
    }

    async fn copy_key(&self, from: &str, to: &str, size: u64) -> Result<()> {
        if size > MAX_COPY {
            return Err(AppError::new("s3_too_large", "files over 5 GB cannot be renamed here"));
        }
        let mut request = Request::new(Method::PUT, to);
        request.headers.push(("x-amz-copy-source", format!("/{}/{}", self.bucket, encode(from, true))));
        let answer = self.text(&request).await?;
        // A copy that fails half-way still answers 200, with an error as its body.
        if answer.contains("<Error>") {
            let error: ErrorResult = parse(&answer)?;
            return Err(AppError::new("s3_failed", format!("{}: {}", error.code, error.message)));
        }
        Ok(())
    }

    /// Rename a file or folder: S3 can only copy and delete, one object at a time. The originals
    /// are deleted after everything has been copied.
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        if from.trim_matches('/').is_empty() || to.trim_matches('/').is_empty() {
            return Err(AppError::invalid("the drive itself cannot be renamed here"));
        }
        if remote_join(to, "").starts_with(&remote_join(from, "")) {
            return Err(AppError::invalid("a folder cannot be moved into itself"));
        }
        let taken = self.size(to).await?.is_some() || !self.page(&self.folder_key(to), true, 1, None).await?.contents.is_empty();
        if taken {
            return Err(AppError::new("file_exists", to));
        }
        let objects = match self.size(from).await? {
            Some(size) => vec![(self.key(from), self.key(to), size)],
            None => {
                let (old, new) = (self.folder_key(from), self.folder_key(to));
                let (objects, _) = self.pages(&old, false).await?;
                objects.into_iter().map(|object| (object.key.clone(), format!("{new}{}", &object.key[old.len()..]), object.size)).collect()
            }
        };
        if objects.is_empty() {
            return Err(AppError::new("remote_not_found", from));
        }
        for (old, new, size) in &objects {
            self.copy_key(old, new, *size).await?;
        }
        for (old, _, _) in &objects {
            self.delete_key(old).await?;
        }
        Ok(())
    }

    /// Download a file to `target`, replacing it.
    pub async fn download(&self, path: &str, target: &Path, on_bytes: OnBytes<'_>) -> Result<()> {
        let key = self.key(path);
        let mut response = self.send(&Request::new(Method::GET, &key)).await?;
        let local = |err| AppError::io(&format!("writing {}", target.display()), err);
        let mut file = tokio::fs::File::create(target).await.map_err(local)?;
        while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
            file.write_all(&chunk).await.map_err(local)?;
            on_bytes(chunk.len())?;
        }
        file.flush().await.map_err(local)
    }

    /// Upload a local file, replacing what is at `path`. Nothing shows up there until all of it
    /// has arrived.
    pub async fn upload(&self, source: &Path, path: &str, on_bytes: OnBytes<'_>) -> Result<()> {
        let local = |err| AppError::io(&format!("reading {}", source.display()), err);
        let mut file = tokio::fs::File::open(source).await.map_err(local)?;
        let size = file.metadata().await.map_err(local)?.len();
        let key = self.key(path);
        if size <= PART_SIZE {
            let mut data = Vec::with_capacity(size as usize);
            file.read_to_end(&mut data).await.map_err(local)?;
            let mut request = Request::new(Method::PUT, &key);
            request.body = data.into();
            return self.send_watched(&request, on_bytes).await.map(|_| ());
        }

        let mut start = Request::new(Method::POST, &key);
        start.query.push(("uploads", String::new()));
        let started: UploadStarted = parse(&self.text(&start).await?)?;
        let outcome = self.upload_parts(&mut file, size, &key, &started.upload_id, on_bytes).await;
        if outcome.is_err() {
            // Parts left behind are invisible, but they are stored and billed.
            let mut abort = Request::new(Method::DELETE, &key);
            abort.query.push(("uploadId", started.upload_id));
            let _ = self.send(&abort).await;
        }
        outcome
    }

    async fn upload_parts(&self, file: &mut tokio::fs::File, size: u64, key: &str, upload_id: &str, on_bytes: OnBytes<'_>) -> Result<()> {
        let part_size = PART_SIZE.max(size.div_ceil(MAX_PARTS));
        let local = |err| AppError::io("reading the file to upload", err);
        let mut done = String::from("<CompleteMultipartUpload>");
        for (index, offset) in (0..size).step_by(part_size as usize).enumerate() {
            let number = index + 1;
            let mut data = vec![0u8; part_size.min(size - offset) as usize];
            file.seek(std::io::SeekFrom::Start(offset)).await.map_err(local)?;
            file.read_exact(&mut data).await.map_err(local)?;
            let mut request = Request::new(Method::PUT, key);
            request.query = vec![("partNumber", number.to_string()), ("uploadId", upload_id.to_string())];
            request.body = data.into();
            let response = self.send_watched(&request, on_bytes).await?;
            let etag = response.headers().get("etag").and_then(|tag| tag.to_str().ok()).unwrap_or_default();
            done += &format!("<Part><PartNumber>{number}</PartNumber><ETag>{}</ETag></Part>", etag.replace('"', "&quot;"));
        }
        done += "</CompleteMultipartUpload>";
        let mut finish = Request::new(Method::POST, key);
        finish.query.push(("uploadId", upload_id.to_string()));
        finish.body = done.into();
        let answer = self.text(&finish).await?;
        if answer.contains("<Error>") {
            let error: ErrorResult = parse(&answer)?;
            return Err(AppError::new("s3_failed", format!("{}: {}", error.code, error.message)));
        }
        Ok(())
    }

    /// Send a body while reporting what has left, and stop as soon as `on_bytes` says so.
    async fn send_watched(&self, request: &Request<'_>, on_bytes: OnBytes<'_>) -> Result<Response> {
        let mut reported = 0u64;
        let mut tries = 1;
        loop {
            let sent = Arc::new(AtomicU64::new(0));
            let (data, counter) = (request.body.clone(), sent.clone());
            let pieces = (0..data.len()).step_by(64 * 1024).map(move |start| {
                let piece = data.slice(start..data.len().min(start + 64 * 1024));
                counter.fetch_add(piece.len() as u64, Ordering::Relaxed);
                Ok::<_, std::io::Error>(piece)
            });
            let work = self.send_once(request, reqwest::Body::wrap_stream(futures_util::stream::iter(pieces)));
            tokio::pin!(work);
            let outcome = loop {
                // A second try starts over; what was reported before is not reported again.
                let now = sent.load(Ordering::Relaxed);
                on_bytes(now.saturating_sub(reported) as usize)?;
                reported = reported.max(now);
                tokio::select! {
                    outcome = &mut work => break outcome,
                    _ = tokio::time::sleep(TICK) => {}
                }
            };
            match outcome {
                Err(err) if tries < TRIES && is_passing(&err) => {
                    tokio::time::sleep(Duration::from_millis(400 * u64::from(tries))).await;
                    tries += 1;
                }
                Err(err) => return Err(err),
                Ok(response) => {
                    on_bytes((request.body.len() as u64).saturating_sub(reported) as usize)?;
                    return Ok(response);
                }
            }
        }
    }
}

/// Worth another try: the connection broke, or the service was busy.
fn is_passing(err: &AppError) -> bool {
    err.code == "endpoint_unreachable" || err.code == "s3_busy"
}

async fn refused(response: Response) -> AppError {
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    let error: ErrorResult = quick_xml::de::from_str(&body).unwrap_or_default();
    let code = match (error.code.as_str(), status) {
        ("InvalidAccessKeyId" | "SignatureDoesNotMatch" | "AuthorizationHeaderMalformed" | "InvalidToken" | "ExpiredToken", _) => "auth_failed",
        ("NoSuchBucket", _) => "bucket_not_found",
        (_, StatusCode::UNAUTHORIZED) => "auth_failed",
        (_, StatusCode::FORBIDDEN) => "access_denied",
        (_, StatusCode::NOT_FOUND) => "remote_not_found",
        (_, status) if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => "s3_busy",
        _ => "s3_failed",
    };
    let detail = if error.code.is_empty() { status.to_string() } else { format!("{}: {}", error.code, error.message) };
    AppError::new(code, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection() -> Connection {
        Connection { provider: "AWS".into(), endpoint: "".into(), region: "us-east-1".into(), access_key_id: "AKIDEXAMPLE".into(), force_path_style: false }
    }

    #[test]
    fn dates() {
        assert_eq!(amz_date(0), "19700101T000000Z");
        assert_eq!(amz_date(1_440_938_160), "20150830T123600Z");
        assert_eq!(parse_time("2015-08-30T12:36:00.000Z"), Some(1_440_938_160));
        assert_eq!(parse_time("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        assert_eq!(parse_time("bad"), None);
    }

    #[test]
    fn encoding() {
        assert_eq!(encode("a b/ü+&.txt", true), "a%20b/%C3%BC%2B%26.txt");
        assert_eq!(encode("a/b", false), "a%2Fb");
        for text in ["a b/ü+&.txt", "100%", "biasa"] {
            assert_eq!(decode(&encode(text, true)), text);
        }
        assert_eq!(decode("a+b%2Bc"), "a b+c");
        assert_eq!(decode("50%é"), "50%é");
    }

    #[test]
    fn addresses_and_keys() {
        let client = S3Client::new(&connection(), "s", "foto", "tim/2026/").unwrap();
        let mut request = Request::new(Method::GET, "a b");
        request.query = vec![("uploadId", "x/y".into()), ("partNumber", "2".into())];
        let (url, headers) = client.sign(&request, 1_440_938_160);
        assert_eq!(url.as_str(), "https://foto.s3.us-east-1.amazonaws.com/a%20b?partNumber=2&uploadId=x%2Fy");
        let authorization = headers["authorization"].to_str().unwrap();
        assert!(authorization.starts_with("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature="));
        assert_eq!(client.key("/a/b"), "tim/2026/a/b");
        assert_eq!(client.folder_key("/"), "tim/2026/");

        // An address that is an IP keeps the bucket in the path.
        let local = Connection { provider: "Other".into(), endpoint: "http://127.0.0.1:9000/".into(), ..connection() };
        let client = S3Client::new(&local, "s", "foto", "").unwrap();
        assert_eq!(client.sign(&Request::new(Method::GET, "x"), 0).0.as_str(), "http://127.0.0.1:9000/foto/x");
        assert_eq!(client.folder_key("/"), "");
        assert_eq!(guess_region("s3.us-west-004.backblazeb2.com"), "us-west-004");
        assert_eq!(guess_region("sgp1.digitaloceanspaces.com"), "us-east-1");
    }

    #[test]
    fn answers_are_read() {
        let xml = r#"<?xml version="1.0"?><ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Name>b</Name><IsTruncated>true</IsTruncated>
            <NextContinuationToken>t&amp;1</NextContinuationToken><Contents><Key>a&amp;b.txt</Key><LastModified>2015-08-30T12:36:00.000Z</LastModified><Size>5</Size></Contents>
            <CommonPrefixes><Prefix>x/</Prefix></CommonPrefixes><Contents><Key>c</Key><Size>0</Size></Contents></ListBucketResult>"#;
        let page: ListResult = parse(xml).unwrap();
        assert!(page.is_truncated);
        assert_eq!(page.next_continuation_token.as_deref(), Some("t&1"));
        assert_eq!(page.contents.iter().map(|object| (object.key.as_str(), object.size)).collect::<Vec<_>>(), [("a&b.txt", 5), ("c", 0)]);
        assert_eq!(page.common_prefixes[0].prefix, "x/");
    }
}
