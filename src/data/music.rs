//! The song playing on Spotify, with cover art, and synced lyrics from LRCLIB.
//! One task polls for every session, and only while there are any.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, Instant};

use anyhow::Context;
use image::{Rgba, RgbaImage, imageops};
use reqwest::StatusCode;
use reqwest::header::RETRY_AFTER;
use serde::Deserialize;
use tokio::sync::Notify;

use super::store::{client, fetch_bytes, read_body};
use crate::term::picture::Picture;

const POLL: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(30);
/// Time given to Spotify to report the next track after a song ends.
const SONG_END_DELAY: Duration = Duration::from_secs(1);
/// Time before its expiry that the access token is replaced.
const TOKEN_MARGIN: Duration = Duration::from_secs(60);
const MAX_JSON_BYTES: usize = 4 << 20;
/// LRCLIB lists several edits of a song. Lyrics are only used from one whose
/// length is this close to Spotify's, or the lines would be out of sync.
const MAX_LENGTH_DIFF_S: f64 = 3.0;
const LYRICS_RETRIES: u32 = 3;
const LYRICS_RETRY: Duration = Duration::from_secs(5);
const MAX_ART_BYTES: usize = 4 << 20;

const COVER_PX: u32 = 200;
const RECORD_PX: u32 = 144;
/// Pictures in one turn of the record.
pub const RECORD_FRAMES: usize = 30;

/// Reply of `currently-playing`.
#[derive(Deserialize)]
struct Playing {
    is_playing: bool,
    progress_ms: Option<u64>,
    currently_playing_type: String,
    item: Option<Item>,
}

/// Reply of `recently-played`.
#[derive(Deserialize)]
struct History {
    items: Vec<HistoryItem>,
}

#[derive(Deserialize)]
struct HistoryItem {
    track: Item,
}

// Podcast episodes have no artists or album.
#[derive(Deserialize)]
struct Item {
    name: String,
    duration_ms: u64,
    #[serde(default)]
    artists: Vec<Artist>,
    #[serde(default)]
    album: Album,
    #[serde(default)]
    external_urls: Links,
}

#[derive(Deserialize)]
struct Artist {
    name: String,
}

#[derive(Default, Deserialize)]
struct Album {
    #[serde(default)]
    images: Vec<AlbumImage>,
}

#[derive(Deserialize)]
struct AlbumImage {
    url: String,
}

#[derive(Default, Deserialize)]
struct Links {
    spotify: Option<String>,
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
    /// `position_ms` is `None` for a track that was played earlier.
    fn new(item: Item, playing: bool, position_ms: Option<u64>) -> Self {
        let artists: Vec<_> = item.artists.into_iter().map(|a| a.name).collect();
        let artist = artists.join(", ");
        let url = item
            .external_urls
            .spotify
            .unwrap_or_else(|| search_url(&item.name, &artist));
        Self {
            playing,
            title: item.name,
            artist,
            url,
            art_url: item.album.images.into_iter().next().map(|i| i.url),
            clock: position_ms
                .filter(|_| item.duration_ms > 0)
                .map(|position_ms| Clock {
                    position_ms,
                    duration_ms: item.duration_ms,
                    at: Instant::now(),
                }),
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

#[derive(Clone, Debug, PartialEq)]
pub struct Lyric {
    pub time_ms: u64,
    pub text: String,
}

/// One search result from LRCLIB.
#[derive(Deserialize)]
struct LyricsResult {
    duration: Option<f64>,
    #[serde(rename = "syncedLyrics")]
    synced: Option<String>,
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

/// Link for a track Spotify gives no url for, such as a local file.
fn search_url(title: &str, artist: &str) -> String {
    let mut url = reqwest::Url::parse("https://open.spotify.com/search").expect("url is valid");
    url.path_segments_mut()
        .expect("https urls have a path")
        .push(&format!("{title} {artist}"));
    url.into()
}

/// Spotify returned 429. It must not be called again until this has passed.
#[derive(Debug)]
struct RateLimited(Duration);

impl std::fmt::Display for RateLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "rate limited for {:?}", self.0)
    }
}

impl std::error::Error for RateLimited {}

/// Time to wait after `e` before calling Spotify again.
fn retry_delay(e: &anyhow::Error) -> Duration {
    e.downcast_ref::<RateLimited>()
        .map_or(RETRY, |limit| limit.0.max(RETRY))
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    expires_in: u64,
}

struct Spotify {
    client_id: String,
    client_secret: String,
    refresh_token: String,
    /// Access token and when to replace it.
    access: Option<(String, Instant)>,
    /// `recently-played` is not called before this. It has its own rate limit.
    history_after: Instant,
}

impl Spotify {
    /// `None` when any of the credentials is unset or empty.
    fn from_env() -> Option<Self> {
        let var = |name| {
            let value = std::env::var(name).ok()?.trim().to_string();
            (!value.is_empty()).then_some(value)
        };
        Some(Self {
            client_id: var("SPOTIFY_CLIENT_ID")?,
            client_secret: var("SPOTIFY_CLIENT_SECRET")?,
            refresh_token: var("SPOTIFY_REFRESH_TOKEN")?,
            access: None,
            history_after: Instant::now(),
        })
    }

    async fn access_token(&mut self) -> anyhow::Result<String> {
        if let Some((token, until)) = &self.access
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let res = client()
            .post("https://accounts.spotify.com/api/token")
            .basic_auth(&self.client_id, Some(&self.client_secret))
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", &self.refresh_token),
            ])
            .send()
            .await?;
        let token: Token = serde_json::from_slice(&read_body(res, MAX_JSON_BYTES).await?)?;
        let life = Duration::from_secs(token.expires_in).saturating_sub(TOKEN_MARGIN);
        self.access = Some((token.access_token.clone(), Instant::now() + life));
        Ok(token.access_token)
    }

    async fn get(&mut self, endpoint: &str) -> anyhow::Result<reqwest::Response> {
        let token = self.access_token().await.context("access token")?;
        let res = client()
            .get(format!("https://api.spotify.com/v1/me/player/{endpoint}"))
            .bearer_auth(token)
            .send()
            .await?;
        match res.status() {
            StatusCode::TOO_MANY_REQUESTS => {
                let wait = res.headers().get(RETRY_AFTER);
                let wait = wait.and_then(|v| v.to_str().ok()?.parse().ok());
                Err(RateLimited(wait.map_or(RETRY, Duration::from_secs)).into())
            }
            StatusCode::UNAUTHORIZED => {
                self.access = None;
                anyhow::bail!("Spotify rejected the access token")
            }
            _ => Ok(res),
        }
    }

    /// The current track, or `None` when no song is playing or paused.
    async fn playing(&mut self) -> anyhow::Result<Option<Track>> {
        let res = self.get("currently-playing").await?;
        // No device is active.
        if res.status() == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        let reply: Playing = serde_json::from_slice(&read_body(res, MAX_JSON_BYTES).await?)?;
        Ok(reply
            .item
            .filter(|_| reply.currently_playing_type == "track")
            .map(|item| Track::new(item, reply.is_playing, reply.progress_ms)))
    }

    /// The track played last, for when nothing has been seen playing yet.
    async fn last_played(&mut self) -> anyhow::Result<Option<Track>> {
        if Instant::now() < self.history_after {
            return Ok(None);
        }
        self.history_after = Instant::now() + RETRY;
        let res = self.get("recently-played?limit=1").await?;
        let reply: History = serde_json::from_slice(&read_body(res, MAX_JSON_BYTES).await?)?;
        let item = reply.items.into_iter().next();
        Ok(item.map(|i| Track::new(i.track, false, None)))
    }
}

/// Poll until the process exits.
pub async fn run() {
    let Some(mut spotify) = Spotify::from_env() else {
        tracing::warn!("SPOTIFY_* variables are not all set, so the music card is hidden");
        return;
    };
    let mut failing = false;
    loop {
        if LISTENERS.load(Ordering::Relaxed) == 0 {
            WAKE.notified().await;
            continue;
        }
        if let Err(e) = poll(&mut spotify).await {
            let delay = retry_delay(&e);
            if !failing {
                tracing::warn!("now playing unavailable, retrying in {delay:?}: {e:#}");
            }
            failing = true;
            tokio::time::sleep(delay).await;
            continue;
        }
        failing = false;
        // Fetch right after the song ends.
        let left = current()
            .track
            .as_ref()
            .filter(|t| t.playing)
            .and_then(Track::position)
            .map(|(pos, len)| Duration::from_millis(len - pos))
            .filter(|left| !left.is_zero())
            .map(|left| left + SONG_END_DELAY);
        tokio::time::sleep(left.unwrap_or(POLL).min(POLL)).await;
    }
}

async fn poll(spotify: &mut Spotify) -> anyhow::Result<()> {
    let old = current();
    let track = match (spotify.playing().await?, &old.track) {
        (Some(track), _) => track,
        // Playback stopped, so the last track stays, without a position.
        (None, Some(last)) => Track {
            playing: false,
            clock: None,
            ..last.clone()
        },
        (None, None) => match spotify.last_played().await {
            Ok(Some(track)) => track,
            Ok(None) => return Ok(()),
            Err(e) => {
                spotify.history_after = Instant::now() + retry_delay(&e);
                tracing::warn!("last played track unavailable: {e:#}");
                return Ok(());
            }
        },
    };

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
    let Some((_, duration_ms)) = track.position() else {
        return;
    };
    for attempt in 0..=LYRICS_RETRIES {
        if attempt > 0 {
            tokio::time::sleep(LYRICS_RETRY).await;
        }
        match fetch_lyrics(&track, duration_ms).await {
            Ok(lines) => {
                change(|m| {
                    if m.track.as_ref().is_some_and(|t| t.same_song(&track)) {
                        m.lyrics = Arc::new(lines);
                    }
                });
                return;
            }
            Err(e) => tracing::debug!("lyrics failed: {e:#}"),
        }
    }
}

async fn fetch_lyrics(track: &Track, duration_ms: u64) -> anyhow::Result<Vec<Lyric>> {
    // LRCLIB finds nothing for several artists joined together.
    let artist = track.artist.split(", ").next().unwrap_or_default();
    let res = client()
        .get("https://lrclib.net/api/search")
        .query(&[
            ("track_name", track.title.as_str()),
            ("artist_name", artist),
        ])
        .send()
        .await?;
    let results = serde_json::from_slice(&read_body(res, MAX_JSON_BYTES).await?)?;
    Ok(pick_lyrics(results, duration_ms as f64 / 1000.0))
}

/// Lines of the result closest in length to the track.
fn pick_lyrics(results: Vec<LyricsResult>, length_s: f64) -> Vec<Lyric> {
    results
        .into_iter()
        .filter_map(|r| Some(((r.duration? - length_s).abs(), r.synced?)))
        .filter(|(diff, _)| *diff <= MAX_LENGTH_DIFF_S)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, lrc)| parse_lrc(&lrc))
        .unwrap_or_default()
}

/// Lines like `[mm:ss.xx] text`. Tags like `[ar:name]` are skipped.
fn parse_lrc(lrc: &str) -> Vec<Lyric> {
    let mut lines: Vec<_> = lrc
        .lines()
        .filter_map(|row| {
            let (time, text) = row.trim().strip_prefix('[')?.split_once(']')?;
            let (min, sec) = time.split_once(':')?;
            let seconds = min.parse::<u32>().ok()? as f64 * 60.0 + sec.parse::<f64>().ok()?;
            Some(Lyric {
                time_ms: (seconds * 1000.0).round() as u64,
                text: text.trim().to_string(),
            })
        })
        .collect();
    lines.sort_by_key(|l| l.time_ms);
    lines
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

    fn item(json: &str) -> Item {
        serde_json::from_str(json).unwrap()
    }

    fn track(progress: u64, playing: bool) -> Track {
        let item = item(r#"{"name": "a & b", "duration_ms": 1000, "artists": [{"name": "c"}]}"#);
        Track::new(item, playing, Some(progress))
    }

    #[test]
    fn position_stops_at_the_end() {
        assert_eq!(track(5000, true).position(), Some((1000, 1000)));
        assert_eq!(track(400, false).position(), Some((400, 1000)));
    }

    #[test]
    fn track_is_read_from_a_spotify_item() {
        let t = Track::new(
            item(
                r#"{"name": "t", "duration_ms": 9, "artists": [{"name": "a"}, {"name": "b"}],
                "album": {"images": [{"url": "big"}, {"url": "small"}]},
                "external_urls": {"spotify": "link"}}"#,
            ),
            false,
            None,
        );
        assert_eq!((t.artist.as_str(), t.url.as_str()), ("a, b", "link"));
        assert_eq!(t.art_url.as_deref(), Some("big"));
        assert_eq!(t.position(), None);
    }

    #[test]
    fn missing_track_url_links_to_a_search() {
        let url = track(0, false).url;
        assert_eq!(url, "https://open.spotify.com/search/a%20&%20b%20c");
    }

    #[test]
    fn long_rate_limits_are_waited_out() {
        let limited = |s| anyhow::Error::from(RateLimited(Duration::from_secs(s)));
        assert_eq!(retry_delay(&limited(13161)), Duration::from_secs(13161));
        assert_eq!(retry_delay(&limited(1)), RETRY);
        assert_eq!(retry_delay(&anyhow::anyhow!("other")), RETRY);
    }

    #[test]
    fn lyrics_come_from_the_closest_length() {
        let results = r#"[
            {"duration": 100.0, "syncedLyrics": null},
            {"duration": 102.0, "syncedLyrics": "[00:01.00] far"},
            {"duration": 101.0, "syncedLyrics": "[ar:x]\n[01:02.50] two\n[00:01.00]one"},
            {"duration": 200.0, "syncedLyrics": "[00:01.00] other edit"}
        ]"#;
        let pick = |length| pick_lyrics(serde_json::from_str(results).unwrap(), length);
        let line = |time_ms, text: &str| Lyric {
            time_ms,
            text: text.into(),
        };
        assert_eq!(pick(100.0), [line(1000, "one"), line(62500, "two")]);
        assert_eq!(pick(150.0), []);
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
