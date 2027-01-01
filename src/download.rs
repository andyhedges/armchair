//! Downloads files over HTTP.

use std::time::Duration;

use anyhow::{Context, Result};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

const TIMEOUT: Duration = Duration::from_secs(15);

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
}
