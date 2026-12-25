//! A decoded image that can be sent to a terminal.

use std::io::Cursor;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine;
use image::{RgbaImage, imageops};

type ScaleKey = (u32, u32, [u32; 4]);

pub struct Picture {
    /// Image id in the Kitty graphics protocol.
    pub id: u32,
    pub img: RgbaImage,
    png: OnceLock<String>,
    scaled: Mutex<Vec<(ScaleKey, Arc<RgbaImage>)>>,
}

impl Picture {
    pub fn new(img: RgbaImage) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1000);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            img,
            png: OnceLock::new(),
            scaled: Mutex::new(Vec::new()),
        }
    }

    /// The image as base64 PNG. Slow the first time, so loaders call it early.
    pub fn png(&self) -> &str {
        self.png.get_or_init(|| {
            let mut png = Cursor::new(Vec::new());
            match self.img.write_to(&mut png, image::ImageFormat::Png) {
                Ok(()) => base64::engine::general_purpose::STANDARD.encode(png.into_inner()),
                Err(e) => {
                    tracing::warn!("png encode failed: {e}");
                    String::new()
                }
            }
        })
    }

    /// `src` in pixels: x, y, width, height.
    pub fn crop_px(&self, src: [f32; 4]) -> [u32; 4] {
        let (w, h) = self.img.dimensions();
        let at = |f: f32, n: u32| ((f * n as f32).round() as u32).min(n - 1);
        let (x, y) = (at(src[0], w), at(src[1], h));
        let len = |f: f32, n: u32, o: u32| ((f * n as f32).round() as u32).clamp(1, n - o);
        [x, y, len(src[2], w, x), len(src[3], h, y)]
    }

    /// Part of the image resized to `w` by `h`. Recent sizes are kept.
    pub fn scaled(&self, w: u32, h: u32, src: [f32; 4]) -> Arc<RgbaImage> {
        let crop = self.crop_px(src);
        let key = (w, h, crop);
        let mut cache = self.scaled.lock().expect("scaled lock poisoned");
        if let Some((_, img)) = cache.iter().find(|(k, _)| *k == key) {
            return img.clone();
        }
        let [x, y, cw, ch] = crop;
        let part = imageops::crop_imm(&self.img, x, y, cw, ch).to_image();
        let img = Arc::new(imageops::resize(
            &part,
            w,
            h,
            imageops::FilterType::Triangle,
        ));
        if cache.len() >= 8 {
            cache.remove(0);
        }
        cache.push((key, img.clone()));
        img
    }
}
