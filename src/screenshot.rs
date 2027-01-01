//! Pictures of what the TV is showing.

use anyhow::{Context, Result};
use serde_json::json;

use crate::{
    Client,
    download::{Downloader, Source},
    guide::{self, Time},
};

pub struct Screenshot {
    pub jpeg: Vec<u8>,
    pub taken: Time,
}

impl Screenshot {
    /// This takes the TV about a second. Apps with copy protection may come
    /// out black.
    pub fn take(tv: &mut Client) -> Result<Self> {
        let taken = guide::now(tv)?;
        let reply = tv.request("tv/executeOneShot", json!({}))?;
        let url = reply["imageUri"]
            .as_str()
            .context("the TV did not provide a screenshot")?;
        let jpeg = Downloader::new(Source::Tv).get(url)?;
        Ok(Self { jpeg, taken })
    }

    /// A name for saving it, such as `tv-2027-01-01-000512.jpg`.
    pub fn file_name(&self) -> String {
        let [year, month, day, hour, minute, second] = self.taken;
        format!("tv-{year}-{month:02}-{day:02}-{hour:02}{minute:02}{second:02}.jpg")
    }
}
