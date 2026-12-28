use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime},
};

use futures_util::StreamExt;
use reqwest::{Certificate, NoProxy, Proxy, StatusCode};
use serde::de::DeserializeOwned;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

use crate::{Artifact, Checksum, Error, hex};

const ATTEMPTS: u32 = 3;
/// How long release lists are used without asking the server again.
const FRESH: Duration = Duration::from_secs(10 * 60);

/// How to reach servers.
#[derive(Debug, Default)]
pub struct Settings {
    /// Use only what was downloaded before.
    pub offline: bool,
    /// Beginnings of addresses, and what to use instead.
    pub mirrors: Vec<(String, String)>,
    pub proxy: Option<String>,
    /// Certificates to trust besides those of the system, in PEM format.
    pub certificates: Option<Vec<u8>>,
}

/// HTTP client with a cache for release metadata.
pub struct Client {
    settings: Settings,
    /// Created when first needed: shims run on every call of `java`, and mostly
    /// without the network.
    http: OnceLock<reqwest::Client>,
    metadata: PathBuf,
    oldest_stale: Mutex<Option<SystemTime>>,
}

impl Client {
    pub fn new(metadata: impl Into<PathBuf>, settings: Settings) -> Self {
        Self {
            settings,
            http: OnceLock::new(),
            metadata: metadata.into(),
            oldest_stale: Mutex::new(None),
        }
    }

    fn http(&self) -> Result<&reqwest::Client, Error> {
        if let Some(http) = self.http.get() {
            return Ok(http);
        }
        let settings = &self.settings;
        let mut http = reqwest::Client::builder()
            .user_agent(concat!("jv/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30));
        if let Some(proxy) = &settings.proxy {
            let proxy = Proxy::all(proxy).map_err(Error::Setup)?;
            http = http.proxy(proxy.no_proxy(NoProxy::from_env()));
        }
        if let Some(pem) = &settings.certificates {
            let certificates = Certificate::from_pem_bundle(pem).map_err(Error::Setup)?;
            http = http.tls_certs_merge(certificates);
        }
        let http = http.build().map_err(Error::Setup)?;
        Ok(self.http.get_or_init(|| http))
    }

    /// When the server was unreachable, the date of the oldest data used instead.
    pub fn stale_since(&self) -> Option<SystemTime> {
        *self.oldest_stale.lock().unwrap()
    }

    /// The address to use for an official one.
    fn actual(&self, url: &str) -> String {
        for (official, mirror) in &self.settings.mirrors {
            if let Some(rest) = url.strip_prefix(official.as_str())
                && rest.starts_with('/')
            {
                return format!("{}{rest}", mirror.trim_end_matches('/'));
            }
        }
        url.to_owned()
    }

    /// Fetches JSON, or `None` if the server has nothing at that address.
    pub(crate) async fn json<T: DeserializeOwned>(&self, url: &str) -> Result<Option<T>, Error> {
        self.metadata(url, |body| {
            serde_json::from_slice(body).map_err(|e| e.to_string())
        })
        .await
    }

    /// Fetches a document and reads it with `parse`, using the cache when possible.
    /// Returns `None` if the server has nothing at that address.
    pub(crate) async fn metadata<T>(
        &self,
        url: &str,
        parse: impl Fn(&[u8]) -> Result<T, String>,
    ) -> Result<Option<T>, Error> {
        let url = &self.actual(url);
        // An empty body records that there was nothing.
        let parse = |body: &[u8]| {
            if body.is_empty() {
                return Ok(None);
            }
            parse(body).map(Some).map_err(|reason| Error::Response {
                url: url.to_owned(),
                reason,
            })
        };
        let path = self
            .metadata
            .join(format!("{}.json", hex(&Sha256::digest(url))));
        let modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
        // A damaged cache entry counts as missing.
        let cached = || fs::read(&path).ok().and_then(|body| parse(&body).ok());

        if modified.is_some_and(|m| m.elapsed().is_ok_and(|age| age < FRESH))
            && let Some(value) = cached()
        {
            return Ok(value);
        }
        if self.settings.offline {
            return cached().ok_or_else(|| Error::Offline(url.to_owned()));
        }
        let http = self.http()?;
        match get(http, url).await {
            Ok(body) => {
                let value = parse(&body)?;
                // The cache is only an optimization, so failing to write is fine.
                let _ = write_atomically(&path, &body);
                Ok(value)
            }
            Err(source) => match (modified, cached()) {
                (Some(modified), Some(value)) => {
                    let mut oldest = self.oldest_stale.lock().unwrap();
                    *oldest = Some(oldest.map_or(modified, |o| o.min(modified)));
                    Ok(value)
                }
                _ => Err(Error::Http {
                    url: url.to_owned(),
                    source,
                }),
            },
        }
    }

    /// Downloads `artifact` to `dest`, which only remains if the checksum matches.
    pub async fn download(
        &self,
        artifact: &Artifact,
        dest: &Path,
        progress: &dyn Fn(u64, Option<u64>),
    ) -> Result<(), Error> {
        if self.settings.offline {
            return Err(Error::Offline(self.actual(&artifact.url)));
        }
        let mut attempt = 1;
        let actual = loop {
            match self.download_once(artifact, dest, progress).await {
                Err(Error::Http { source, .. }) if attempt < ATTEMPTS && is_transient(&source) => {
                    backoff(attempt).await;
                    attempt += 1;
                }
                result => break result,
            }
        };
        let result = actual.and_then(|actual| {
            let (Checksum::Sha1(expected)
            | Checksum::Sha256(expected)
            | Checksum::Sha512(expected)) = &artifact.checksum;
            if actual.eq_ignore_ascii_case(expected) {
                return Ok(());
            }
            Err(Error::Checksum {
                file: artifact.file_name.clone(),
                expected: expected.clone(),
                actual,
            })
        });
        if result.is_err() {
            let _ = fs::remove_file(dest);
        }
        result
    }

    async fn download_once(
        &self,
        artifact: &Artifact,
        dest: &Path,
        progress: &dyn Fn(u64, Option<u64>),
    ) -> Result<String, Error> {
        let url = self.actual(&artifact.url);
        let http = |source| Error::Http {
            url: url.clone(),
            source,
        };
        let response = self.http()?.get(&url).send().await.map_err(http)?;
        let response = response.error_for_status().map_err(http)?;
        let total = response.content_length();
        let mut body = response.bytes_stream();
        let mut file = File::create(dest).map_err(Error::io(dest))?;
        let mut hasher = Hasher::new(&artifact.checksum);
        let mut done = 0;
        progress(0, total);
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(http)?;
            file.write_all(&chunk).map_err(Error::io(dest))?;
            hasher.update(&chunk);
            done += chunk.len() as u64;
            progress(done, total);
        }
        Ok(hasher.finish())
    }
}

enum Hasher {
    Sha1(Sha1),
    Sha256(Sha256),
    Sha512(Sha512),
}

impl Hasher {
    fn new(checksum: &Checksum) -> Self {
        match checksum {
            Checksum::Sha1(_) => Self::Sha1(Sha1::new()),
            Checksum::Sha256(_) => Self::Sha256(Sha256::new()),
            Checksum::Sha512(_) => Self::Sha512(Sha512::new()),
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha1(hasher) => hasher.update(bytes),
            Self::Sha256(hasher) => hasher.update(bytes),
            Self::Sha512(hasher) => hasher.update(bytes),
        }
    }

    fn finish(self) -> String {
        match self {
            Self::Sha1(hasher) => hex(&hasher.finalize()),
            Self::Sha256(hasher) => hex(&hasher.finalize()),
            Self::Sha512(hasher) => hex(&hasher.finalize()),
        }
    }
}

async fn get(http: &reqwest::Client, url: &str) -> reqwest::Result<Vec<u8>> {
    retry(async || {
        let response = http.get(url).send().await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        Ok(response.error_for_status()?.bytes().await?.into())
    })
    .await
}

async fn retry<T>(mut request: impl AsyncFnMut() -> reqwest::Result<T>) -> reqwest::Result<T> {
    let mut attempt = 1;
    loop {
        match request().await {
            Err(error) if attempt < ATTEMPTS && is_transient(&error) => {
                backoff(attempt).await;
                attempt += 1;
            }
            result => return result,
        }
    }
}

async fn backoff(attempt: u32) {
    tokio::time::sleep(Duration::from_millis(250 << attempt)).await;
}

/// Everything but a definitive answer from the server is worth retrying.
fn is_transient(error: &reqwest::Error) -> bool {
    error.status().is_none_or(|status| {
        status.is_server_error()
            || matches!(
                status,
                StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
            )
    })
}

fn write_atomically(path: &Path, body: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temporary, body)?;
    fs::rename(&temporary, path).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })
}
