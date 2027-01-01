//! Downloads files over HTTP.

use std::time::Duration;

use anyhow::{Context, Result};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

const TIMEOUT: Duration = Duration::from_secs(15);
const LARGE_TIMEOUT: Duration = Duration::from_secs(120);
/// The most that a large file may unpack to, in bytes.
const LARGE_LIMIT: u64 = 100_000_000;

#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Internet,
    /// The TV itself, whose certificate is self-signed.
    Tv,
}

pub struct Downloader(Agent);

impl Downloader {
    pub fn new(source: Source) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .disable_verification(source == Source::Tv)
            .build();
        let config = Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .tls_config(tls)
            .build();
        Self(config.into())
    }

    pub fn get(&self, url: &str) -> Result<Vec<u8>> {
        let mut reply = self.0.get(url).call().context("download failed")?;
        reply.body_mut().read_to_vec().context("download failed")
    }

    /// Get a file that may be too large for `get`.
    pub fn get_large(&self, url: &str) -> Result<Vec<u8>> {
        let request = self.0.get(url).config().timeout_global(Some(LARGE_TIMEOUT));
        let mut reply = request.build().call().context("download failed")?;
        let body = reply.body_mut().with_config().limit(LARGE_LIMIT);
        body.read_to_vec().context("download failed")
    }
}
