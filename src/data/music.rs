//! The song playing on Spotify, from the website's API: track, cover art and
//! synced lyrics. One task polls for every session, and only while there are any.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use image::{Rgba, RgbaImage, imageops};
use reqwest::header::HeaderValue;
use serde::Deserialize;
use tokio::sync::Notify;

use super::store::{fetch_bytes, read_body};
use crate::term::picture::Picture;

const POLL: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(30);
/// Time given to Spotify to report the next track after a song ends.
const SONG_END_DELAY: Duration = Duration::from_secs(1);
/// Most a reported position is advanced for time spent in the API's cache.
const MAX_RESPONSE_AGE_MS: u64 = 5_000;
const LYRICS_RETRIES: u32 = 3;
const LYRICS_RETRY: Duration = Duration::from_secs(5);
const MAX_ART_BYTES: usize = 4 << 20;

const COVER_PX: u32 = 200;
const RECORD_PX: u32 = 144;
/// Pictures in one turn of the record.
pub const RECORD_FRAMES: usize = 30;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    is_playing: bool,
    title: String,
    artist: String,
    album_art: Option<String>,
    url: Option<String>,
    progress_ms: Option<u64>,
    duration_ms: Option<u64>,
    as_of: Option<u64>,
}

/// Playback position, measured at `at`.
#[derive(Clone, Copy, Debug)]
struct Clock {
    position_ms: u64,
    duration_ms: u64,
    at: Instant,
}

#[derive(Clone, Debug)]
pub struct Track {
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub url: String,
    pub art_url: Option<String>,
    clock: Option<Clock>,
}

impl Track {
    fn new(r: Response) -> Self {
        let clock = match (r.progress_ms, r.duration_ms, r.as_of) {
            (Some(progress), Some(duration_ms), Some(as_of)) if duration_ms > 0 => {
                let age = if r.is_playing {
                    now_ms().saturating_sub(as_of).min(MAX_RESPONSE_AGE_MS)
                } else {
                    0
                };
                Some(Clock {
                    position_ms: progress + age,
                    duration_ms,
                    at: Instant::now(),
                })
            }
            _ => None,
        };
        let url = r.url.unwrap_or_else(|| {
            query(
                "/api/spotify",
                &[("title", &r.title), ("artist", &r.artist)],
            )
        });
        Self {
            playing: r.is_playing,
            title: r.title,
            artist: r.artist,
            url,
            art_url: r.album_art,
            clock,
        }
    }

    /// Current position and length in ms.
    pub fn position(&self) -> Option<(u64, u64)> {
        let c = self.clock?;
        let run = if self.playing {
            c.at.elapsed().as_millis() as u64
        } else {
            0
        };
        Some(((c.position_ms + run).min(c.duration_ms), c.duration_ms))
    }

    fn same_song(&self, o: &Track) -> bool {
        self.title == o.title && self.artist == o.artist
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lyric {
    pub time_ms: u64,
    pub text: String,
}

#[derive(Deserialize)]
struct LyricsDoc {
    lines: Vec<Lyric>,
}

/// Pictures for one album cover.
pub struct Art {
    pub url: String,
    pub cover: Arc<Picture>,
    /// Right half of the record at each angle. The cover hides the left half.
    pub record: Vec<Arc<Picture>>,
}

#[derive(Clone, Default)]
pub struct Music {
    pub track: Option<Track>,
    pub art: Option<Arc<Art>>,
    /// Lines for the current track. Empty until loaded, or when there are none.
    pub lyrics: Arc<Vec<Lyric>>,
}

static MUSIC: LazyLock<RwLock<Arc<Music>>> = LazyLock::new(RwLock::default);
static LISTENERS: AtomicUsize = AtomicUsize::new(0);
static WAKE: Notify = Notify::const_new();

pub fn current() -> Arc<Music> {
    MUSIC.read().expect("music lock poisoned").clone()
}

fn change(f: impl FnOnce(&mut Music)) {
    let mut music = MUSIC.write().expect("music lock poisoned");
    f(Arc::make_mut(&mut music));
}

/// Keeps the poller running while it is alive.
pub struct Listener;

impl Listener {
    pub fn new() -> Self {
        LISTENERS.fetch_add(1, Ordering::Relaxed);
        WAKE.notify_one();
        Self
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        LISTENERS.fetch_sub(1, Ordering::Relaxed);
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn query(path: &str, params: &[(&str, &str)]) -> String {
    static BASE: LazyLock<String> = LazyLock::new(|| {
        let base = std::env::var("SITE_URL").unwrap_or_else(|_| "https://seanyang.ca".into());
        base.trim_end_matches('/').to_string()
    });
    let url = format!("{}{path}", *BASE);
    reqwest::Url::parse_with_params(&url, params).map_or(url, String::from)
}

/// Header that Vercel's firewall rule checks to skip the bot challenge.
const KEY_HEADER: &str = "x-tui-key";

/// A request to the website's API, with the key when there is one.
fn site_request(url: &str, key: Option<&HeaderValue>) -> reqwest::RequestBuilder {
    // Redirects are not followed, so the key never reaches another host.
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        reqwest::Client::builder()
            .user_agent(concat!(
                env!("CARGO_PKG_NAME"),
                "/",
                env!("CARGO_PKG_VERSION")
            ))
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("HTTP client options are valid")
    });
    let request = CLIENT.get(url);
    match key {
        Some(key) => request.header(KEY_HEADER, key.clone()),
        None => request,
    }
}

/// `SITE_API_KEY`, or `None` when it is unset, empty or not a valid header.
fn site_key() -> Option<&'static HeaderValue> {
    static KEY: LazyLock<Option<HeaderValue>> = LazyLock::new(|| {
        let key = std::env::var("SITE_API_KEY").ok()?;
        parse_key(&key)
    });
    KEY.as_ref()
}

fn parse_key(key: &str) -> Option<HeaderValue> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    match HeaderValue::from_str(key) {
        Ok(mut value) => {
            // Keeps the key out of debug output.
            value.set_sensitive(true);
            Some(value)
        }
        Err(_) => {
            tracing::warn!("SITE_API_KEY has characters a header can't hold, ignoring it");
            None
        }
    }
}

/// Poll until the process exits.
pub async fn run() {
    let mut bust = false;
    let mut failing = false;
    loop {
        if LISTENERS.load(Ordering::Relaxed) == 0 {
            WAKE.notified().await;
            continue;
        }
        if let Err(e) = poll(bust).await {
            // A 403 means the site's bot protection is blocking this server.
            if !failing {
                tracing::warn!("now playing unavailable, retrying every {RETRY:?}: {e:#}");
            }
            (failing, bust) = (true, false);
            tokio::time::sleep(RETRY).await;
            continue;
        }
        failing = false;
        // Fetch right after the song ends, skipping the CDN's cached reply.
        let left = current()
            .track
            .as_ref()
            .filter(|t| t.playing)
            .and_then(Track::position)
            .map(|(pos, len)| Duration::from_millis(len - pos))
            .filter(|left| !left.is_zero())
            .map(|left| left + SONG_END_DELAY);
        bust = left.is_some_and(|left| left < POLL);
        tokio::time::sleep(left.unwrap_or(POLL).min(POLL)).await;
    }
}

async fn poll(bust: bool) -> anyhow::Result<()> {
    let now = now_ms().to_string();
    let params: &[(&str, &str)] = if bust { &[("t", &now)] } else { &[] };
    let url = query("/api/spotify/now-playing", params);
    let bytes = read_body(site_request(&url, site_key()).send().await?, 1 << 16).await?;
    let response: Response = serde_json::from_slice(&bytes)?;
    if response.title.is_empty() {
        change(|m| *m = Music::default());
        return Ok(());
    }
    let track = Track::new(response);

    let old = current();
    let new_song = !old.track.as_ref().is_some_and(|t| t.same_song(&track));
    let had_clock = old.track.as_ref().is_some_and(|t| t.clock.is_some());
    let new_art = old.track.as_ref().map(|t| &t.art_url) != Some(&track.art_url);
    change(|m| {
        if new_song {
            m.lyrics = Arc::default();
        }
        if new_art {
            m.art = None;
        }
        m.track = Some(track.clone());
    });
    if track.clock.is_some() && (new_song || !had_clock) {
        tokio::spawn(load_lyrics(track.clone()));
    }
    if let Some(url) = track.art_url
        && new_art
    {
        tokio::spawn(load_art(url));
    }
    Ok(())
}

async fn load_lyrics(track: Track) {
    let Some((_, duration)) = track.position() else {
        return;
    };
    let url = query(
        "/api/spotify/lyrics",
        &[
            ("title", &track.title),
            ("artist", &track.artist),
            ("durationMs", &duration.to_string()),
        ],
    );
    for attempt in 0..=LYRICS_RETRIES {
        if attempt > 0 {
            tokio::time::sleep(LYRICS_RETRY).await;
        }
        let lines = match site_request(&url, site_key()).send().await {
            Ok(res) if res.status().is_server_error() => continue,
            Ok(res) => res.json::<LyricsDoc>().await.map(|d| d.lines),
            Err(_) => continue,
        };
        change(|m| {
            if m.track.as_ref().is_some_and(|t| t.same_song(&track)) {
                m.lyrics = Arc::new(lines.unwrap_or_default());
            }
        });
        return;
    }
}

async fn load_art(url: String) {
    let art = async {
        let host = reqwest::Url::parse(&url)?;
        let host = host.host_str().unwrap_or_default();
        anyhow::ensure!(
            host.ends_with(".scdn.co") || host.ends_with(".spotifycdn.com"),
            "unexpected art host {host}"
        );
        let bytes = fetch_bytes(&url, MAX_ART_BYTES).await?;
        let url = url.clone();
        tokio::task::spawn_blocking(move || Ok(draw_art(url, &image::load_from_memory(&bytes)?)))
            .await?
    };
    match art.await {
        Ok(art) => change(|m| {
            let shown = m.track.as_ref().and_then(|t| t.art_url.as_ref());
            if shown == Some(&art.url) {
                m.art = Some(Arc::new(art));
            }
        }),
        Err(e) => {
            tracing::warn!("album art failed: {e:#}");
            // Clearing the url makes the next poll try again.
            change(|m| {
                if let Some(t) = m
                    .track
                    .as_mut()
                    .filter(|t| t.art_url.as_ref() == Some(&url))
                {
                    t.art_url = None;
                }
            });
        }
    }
}

type Px = [f32; 3];

fn px(p: &Rgba<u8>) -> Px {
    std::array::from_fn(|i| f32::from(p.0[i]) / 255.0)
}

fn load_embedded(bytes: &[u8], size: u32) -> RgbaImage {
    let img = image::load_from_memory(bytes).expect("embedded image is valid");
    imageops::resize(&img.to_rgba8(), size, size, imageops::FilterType::Triangle)
}

fn draw_art(url: String, art: &image::DynamicImage) -> Art {
    let art = art.to_rgba8();
    let label = dominant_color(&art);
    let cover = Picture::new(draw_cover(&art));
    cover.png();

    let mut record = load_embedded(include_bytes!("../../assets/record.png"), RECORD_PX);
    tint_label(&mut record, label);
    let record = (0..RECORD_FRAMES)
        .map(|i| {
            let angle = i as f32 / RECORD_FRAMES as f32 * std::f32::consts::TAU;
            let pic = Picture::new(right_half_rotated(&record, angle));
            pic.png();
            Arc::new(pic)
        })
        .collect();
    Art {
        url,
        cover: Arc::new(cover),
        record,
    }
}

/// The art with the site's two grain textures over it and rounded corners.
fn draw_cover(art: &RgbaImage) -> RgbaImage {
    let size = COVER_PX;
    let mut out = imageops::resize(art, size, size, imageops::FilterType::Triangle);
    let grain = load_embedded(include_bytes!("../../assets/cover-tex.jpg"), size);
    let light = load_embedded(include_bytes!("../../assets/cover-tex2.jpg"), size);
    let radius = size as f32 / 30.0;
    for (x, y, p) in out.enumerate_pixels_mut() {
        let (a, g, l) = (px(p), px(grain.get_pixel(x, y)), px(light.get_pixel(x, y)));
        for i in 0..3 {
            let overlay = if a[i] <= 0.5 {
                2.0 * a[i] * g[i]
            } else {
                1.0 - 2.0 * (1.0 - a[i]) * (1.0 - g[i])
            };
            let v = a[i] + (overlay - a[i]) * 0.5;
            let screen = 1.0 - (1.0 - v) * (1.0 - l[i]);
            p.0[i] = ((v + (screen - v) * 0.08) * 255.0).round() as u8;
        }
        // Distance past the corner circle's center on each axis.
        let past = |v: u32| (radius - 0.5 - v.min(size - 1 - v) as f32).max(0.0);
        let edge = radius - past(x).hypot(past(y));
        p.0[3] = (edge.clamp(0.0, 1.0) * 255.0) as u8;
    }
    out
}

fn hsl_sl(p: Px) -> (f32, f32) {
    let max = p[0].max(p[1]).max(p[2]);
    let min = p[0].min(p[1]).min(p[2]);
    let l = (max + min) / 2.0;
    let s = if max == min {
        0.0
    } else {
        (max - min) / (1.0 - (2.0 * l - 1.0).abs())
    };
    (s, l)
}

/// The most saturated cell of a 16 by 16 version of the art.
fn dominant_color(art: &RgbaImage) -> Px {
    let small = imageops::resize(art, 16, 16, imageops::FilterType::Triangle);
    let mut best = ([0x8a, 0x5c, 0x42].map(|c: u8| f32::from(c) / 255.0), -1.0);
    for p in small.pixels().filter(|p| p.0[3] >= 128) {
        let (s, l) = hsl_sl(px(p));
        if (0.12..=0.92).contains(&l) && s > best.1 {
            best = (px(p), s);
        }
    }
    best.0
}

/// CSS `mix-blend-mode: color`: hue and saturation of `color`, luminosity of `base`.
fn blend_color(base: Px, color: Px) -> Px {
    let lum = |c: Px| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let d = lum(base) - lum(color);
    let c = color.map(|v| v + d);
    let l = lum(c);
    let min = c[0].min(c[1]).min(c[2]);
    let max = c[0].max(c[1]).max(c[2]);
    c.map(|v| {
        let v = if min < 0.0 {
            l + (v - l) * l / (l - min)
        } else {
            v
        };
        if max > 1.0 {
            l + (v - l) * (1.0 - l) / (max - l)
        } else {
            v
        }
        .clamp(0.0, 1.0)
    })
}

fn tint_label(record: &mut RgbaImage, color: Px) {
    let size = record.width() as f32;
    for (x, y, p) in record.enumerate_pixels_mut() {
        let r = (x as f32 + 0.5 - size / 2.0).hypot(y as f32 + 0.5 - size / 2.0);
        if r <= size * 0.18 {
            let c = blend_color(px(p), color);
            for (out, v) in p.0.iter_mut().zip(c) {
                *out = (v * 255.0).round() as u8;
            }
        }
    }
}

/// The right half of a square holding the record at 95% size, turned clockwise.
fn right_half_rotated(record: &RgbaImage, angle: f32) -> RgbaImage {
    let size = record.width();
    let half = size as f32 / 2.0;
    let (sin, cos) = angle.sin_cos();
    RgbaImage::from_fn(size / 2, size, |x, y| {
        let dx = (x as f32 + 0.5) / 0.95;
        let dy = (y as f32 + 0.5 - half) / 0.95;
        let sx = half + dx * cos + dy * sin - 0.5;
        let sy = half - dx * sin + dy * cos - 0.5;
        // Past the disc edge, fade out over one pixel.
        let edge = (half - 1.0 - dx.hypot(dy)).clamp(0.0, 1.0);
        if edge == 0.0 {
            return Rgba([0; 4]);
        }
        let mut p = imageops::interpolate_bilinear(record, sx.max(0.0), sy.max(0.0))
            .unwrap_or(Rgba([0; 4]));
        p.0[3] = (f32::from(p.0[3]) * edge) as u8;
        p
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(progress: u64, playing: bool) -> Track {
        Track::new(Response {
            is_playing: playing,
            title: "a & b".into(),
            artist: "c".into(),
            album_art: None,
            url: None,
            progress_ms: Some(progress),
            duration_ms: Some(1000),
            as_of: Some(now_ms()),
        })
    }

    #[test]
    fn position_stops_at_the_end() {
        assert_eq!(track(5000, true).position(), Some((1000, 1000)));
        assert_eq!(track(400, false).position(), Some((400, 1000)));
    }

    #[test]
    fn key_is_sent_only_when_set() {
        let header = |key: &str| {
            let request = site_request("https://seanyang.ca/x", parse_key(key).as_ref());
            request.build().unwrap().headers().get(KEY_HEADER).cloned()
        };
        assert_eq!(header("abc\n").unwrap(), "abc");
        assert_eq!(header("  "), None);
        assert_eq!(header("a\nb"), None);
    }

    #[test]
    fn missing_track_url_links_to_the_site() {
        let url = track(0, false).url;
        assert!(url.ends_with("/api/spotify?title=a+%26+b&artist=c"));
    }

    #[test]
    fn art_has_the_expected_pictures() {
        let red = RgbaImage::from_pixel(64, 64, Rgba([200, 20, 20, 255]));
        assert!(dominant_color(&red)[0] > 0.7);
        let art = draw_art("u".into(), &red.into());
        assert_eq!(art.record.len(), RECORD_FRAMES);
        assert_eq!(art.record[0].img.dimensions(), (RECORD_PX / 2, RECORD_PX));
        assert_eq!(art.cover.img.get_pixel(0, 0).0[3], 0);
        assert_eq!(art.cover.img.get_pixel(100, 100).0[3], 255);
    }
}
