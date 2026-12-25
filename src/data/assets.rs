//! Logos and demo pictures from the website, fetched when first needed.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use image::imageops::FilterType;

use super::store::{base_url, fetch_bytes};
use crate::term::picture::Picture;

const MAX_BYTES: usize = 8 << 20;
/// Pictures are scaled down to this width before they are sent.
const MAX_WIDTH: u32 = 800;
const RETRY_AFTER: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub enum Asset {
    Loading,
    Failed(Instant),
    Ready(Arc<Picture>),
}

static ASSETS: LazyLock<Mutex<HashMap<String, Asset>>> = LazyLock::new(Mutex::default);

pub fn is_video(path: &str) -> bool {
    path.ends_with(".mp4")
}

/// Path of the picture that stands for `path`. Videos have a still image.
fn picture_path(path: &str) -> String {
    match path
        .strip_prefix("/assets/demos/")
        .and_then(|p| p.strip_suffix(".mp4"))
    {
        Some(name) => format!("/assets/stills/{name}.webp"),
        None => path.to_string(),
    }
}

/// The asset at a site path like `/assets/logos/moss.webp`. Starts the
/// download on the first call.
pub fn get(path: &str) -> Asset {
    let path = picture_path(path);
    let mut assets = ASSETS.lock().expect("assets lock poisoned");
    match assets.get(&path) {
        Some(Asset::Failed(at)) if at.elapsed() > RETRY_AFTER => {}
        Some(asset) => return asset.clone(),
        None => {}
    }
    assets.insert(path.clone(), Asset::Loading);
    tokio::spawn(async move {
        let asset = match load(&path).await {
            Ok(pic) => Asset::Ready(Arc::new(pic)),
            Err(e) => {
                tracing::warn!("asset {path} failed: {e:#}");
                Asset::Failed(Instant::now())
            }
        };
        let mut assets = ASSETS.lock().expect("assets lock poisoned");
        assets.insert(path, asset);
    });
    Asset::Loading
}

async fn load(path: &str) -> anyhow::Result<Picture> {
    anyhow::ensure!(path.starts_with("/assets/"), "not an asset path");
    // The data files are in `public/data` and the assets in `public/assets`.
    let base = base_url();
    let base = base.trim_end_matches('/').trim_end_matches("/data");
    let bytes = fetch_bytes(&format!("{base}{path}"), MAX_BYTES).await?;
    tokio::task::spawn_blocking(move || {
        let mut img = image::load_from_memory(&bytes)?;
        if img.width() > MAX_WIDTH {
            img = img.resize(MAX_WIDTH, u32::MAX, FilterType::Triangle);
        }
        let pic = Picture::new(img.to_rgba8());
        pic.png();
        Ok(pic)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn videos_use_their_still() {
        assert_eq!(
            picture_path("/assets/demos/crustty.mp4"),
            "/assets/stills/crustty.webp"
        );
        assert_eq!(
            picture_path("/assets/demos/bucket.webp"),
            "/assets/demos/bucket.webp"
        );
    }
}
