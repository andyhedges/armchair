//! Loads channel logos and app icons in the background.

use std::{env, fs, path::PathBuf, thread};

use anyhow::{Context as _, Result};
use eframe::egui::{ColorImage, Context, TextureOptions};
use lgtv::download::{Downloader, Source};

use crate::worker::Shared;

/// The largest size any image is shown at, allowing for sharp displays.
const MAX_SIZE: (u32, u32) = (160, 90);

/// Load images one by one into the shared state, under their URLs. Those from
/// the internet are kept on disk, so each is fetched only once.
pub fn load(ctx: Context, shared: Shared, source: Source, urls: Vec<String>) {
    thread::spawn(move || {
        let downloader = Downloader::new(source);
        for url in urls {
            if shared.lock().images.contains_key(&url) {
                continue;
            }
            // Images are decoration: without one, the name is shown instead.
            let Ok(image) = fetch(&downloader, source, &url) else {
                continue;
            };
            let texture = ctx.load_texture(&url, image, TextureOptions::LINEAR);
            shared.update(|state| drop(state.images.insert(url, texture)));
        }
    });
}

fn fetch(downloader: &Downloader, source: Source, url: &str) -> Result<ColorImage> {
    let cached = match source {
        Source::Internet => cache_path(url),
        Source::Tv => None,
    };
    if let Some(image) = cached
        .as_ref()
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| decode(&bytes, MAX_SIZE).ok())
    {
        return Ok(image);
    }
    let bytes = downloader.get(url)?;
    let image = decode(&bytes, MAX_SIZE)?;
    if let Some(path) = cached {
        // Without a cache it is only slower next time.
        let _ = path.parent().map(fs::create_dir_all);
        let _ = fs::write(path, bytes);
    }
    Ok(image)
}

/// Decode an image, shrinking it to fit a maximum width and height.
pub fn decode(bytes: &[u8], max: (u32, u32)) -> Result<ColorImage> {
    let mut image = image::load_from_memory(bytes).context("not an image")?;
    if image.width() > max.0 || image.height() > max.1 {
        image = image.thumbnail(max.0, max.1);
    }
    let image = image.into_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, &image))
}

fn cache_path(url: &str) -> Option<PathBuf> {
    let home = env::home_dir()?;
    let caches = if cfg!(target_os = "macos") {
        home.join("Library/Caches")
    } else {
        home.join(".cache")
    };
    Some(caches.join("lgtv/logos").join(file_name(url)?))
}

/// The URL's file name, if it is safe to use as one here.
fn file_name(url: &str) -> Option<&str> {
    let (_, name) = url.rsplit_once('/')?;
    let is_safe = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    (!name.is_empty() && !name.starts_with('.') && name.chars().all(is_safe)).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_uses_safe_file_names() {
        let base = "https://example.com/get?path=/img";
        assert_eq!(file_name(&format!("{base}/1-a_2.png")), Some("1-a_2.png"));
        for name in ["", "..", ".hidden", "a%2Fb.png", "a?b", "a\\b"] {
            assert_eq!(file_name(&format!("{base}/{name}")), None, "{name}");
        }
    }

    #[test]
    fn shrinks_large_images_and_rejects_junk() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(356, 200)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        assert_eq!(
            decode(png.get_ref(), MAX_SIZE).unwrap().resolution(),
            [160, 90]
        );
        assert!(decode(b"<html>Not found</html>", MAX_SIZE).is_err());
    }
}
