//! Keeps a recent picture of the TV's screen while someone is looking at it.

use std::{
    thread::{self, sleep},
    time::Duration,
};

use anyhow::Result;
use eframe::egui::{Context, TextureHandle, TextureOptions};
use lgtv::{Client, Config, screenshot::Screenshot};

use crate::{
    images,
    worker::{Link, Shared},
};

const CHECK: Duration = Duration::from_millis(250);
/// Taking pictures constantly might disturb what is being watched.
const INTERVAL: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(10);
/// The window redraws at least this often while it is visible.
const LOOKING: Duration = Duration::from_secs(8);
const MAX_SIZE: (u32, u32) = (1280, 720);

pub struct Preview {
    pub image: TextureHandle,
    pub screenshot: Screenshot,
}

/// Take pictures on a thread, with its own connection to the TV, so that they
/// do not hold up commands.
pub fn start(ctx: Context, shared: Shared) {
    thread::spawn(move || {
        let mut tv = None;
        loop {
            sleep(CHECK);
            let is_wanted = {
                let mut state = shared.lock();
                let is_wanted = state.link == Link::On
                    && state.preview_seen.is_some_and(|at| at.elapsed() < LOOKING);
                if !is_wanted {
                    // It would be out of date by the time anyone looks again.
                    state.preview = None;
                }
                is_wanted
            };
            if !is_wanted {
                tv = None;
                continue;
            }
            let result = take(&ctx, &mut tv);
            let wait = if result.is_ok() { INTERVAL } else { RETRY };
            if result.is_err() {
                tv = None;
            }
            shared.update(|state| match result {
                Ok(preview) => {
                    state.preview = Some(preview);
                    state.preview_error = None;
                }
                Err(e) => state.preview_error = Some(format!("{e:#}")),
            });
            sleep(wait);
        }
    });
}

fn take(ctx: &Context, tv: &mut Option<Client>) -> Result<Preview> {
    let tv = match tv {
        Some(tv) => tv,
        None => tv.insert(Config::load()?.connect(|| {})?),
    };
    let screenshot = Screenshot::take(tv)?;
    let image = images::decode(&screenshot.jpeg, MAX_SIZE)?;
    Ok(Preview {
        image: ctx.load_texture("preview", image, TextureOptions::LINEAR),
        screenshot,
    })
}
