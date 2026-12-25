//! The now-playing card: album cover with a spinning record behind it, song
//! info, progress and the current lyric line.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::page::bar;
use super::theme::{self, Style, mix};
use crate::app::{App, Images, Target};
use crate::data::music::{Art, Music, RECORD_FRAMES, Track};
use crate::term::canvas::{Canvas, Place, Rect, Slot, ellipsis, width, wrap};

/// Columns left of the panel, and its width with the record out.
pub const MARGIN: i32 = 3;
pub const PANEL_W: i32 = 22;

const SLIDE: Duration = Duration::from_millis(1000);
const FLIP: Duration = Duration::from_millis(900);
const SPIN: Duration = Duration::from_millis(5000);
const LYRIC_SLIDE: Duration = Duration::from_millis(350);
const LYRIC_ROWS: i32 = 3;

/// A cover and the url it came from. The art is `None` while it loads.
type Cover = (Option<String>, Option<Arc<Art>>);

#[derive(Default)]
pub struct Card {
    music: Arc<Music>,
    cover: Option<Cover>,
    /// Start of the cover flip, and the cover it started from.
    flip: Option<(Instant, Cover)>,
    record: Slide,
    lyric: Option<Line>,
}

/// Position of the record: 0 behind the cover, 1 out.
#[derive(Default)]
struct Slide {
    out: bool,
    since: Option<Instant>,
}

impl Slide {
    fn at(&self, now: Instant) -> f32 {
        let t = self.since.map_or(1.0, |s| {
            (now.duration_since(s).as_secs_f32() / SLIDE.as_secs_f32()).min(1.0)
        });
        let eased = 1.0 - (1.0 - t).powi(2);
        if self.out { eased } else { 1.0 - eased }
    }
}

/// The lyric line shown, and the one it replaced.
struct Line {
    song: String,
    text: Option<String>,
    index: Option<usize>,
    old: Option<String>,
    since: Instant,
}

impl Card {
    pub fn update(&mut self, music: &Arc<Music>, now: Instant) {
        self.music = music.clone();
        let Some(track) = &music.track else {
            self.cover = None;
            self.flip = None;
            self.lyric = None;
            return;
        };
        if self
            .flip
            .as_ref()
            .is_some_and(|(at, _)| now.duration_since(*at) >= FLIP)
        {
            self.flip = None;
        }

        let hidden = !self.record.out && self.record.at(now) == 0.0;
        let next = (track.art_url.clone(), music.art.clone());
        match &mut self.cover {
            None => self.cover = Some(next),
            Some(cover) if cover.0 == next.0 => cover.1 = next.1,
            // A new cover: wait for the record to slide in, then flip.
            Some(cover) if hidden && self.flip.is_none() => {
                self.flip = Some((now, std::mem::replace(cover, next)));
            }
            Some(_) => {}
        }

        let ready = self
            .cover
            .as_ref()
            .is_some_and(|c| c.0 == track.art_url && c.1.is_some());
        let out = track.playing && ready && self.flip.is_none();
        if out != self.record.out {
            self.record = Slide {
                out,
                since: Some(now),
            };
        }
        self.update_lyric(now);
    }

    fn update_lyric(&mut self, now: Instant) {
        let Some(track) = self.music.track.as_ref().filter(|t| t.playing) else {
            self.lyric = None;
            return;
        };
        let song = format!("{}\n{}", track.title, track.artist);
        if self.lyric.as_ref().is_none_or(|l| l.song != song) {
            self.lyric = Some(Line {
                song,
                text: None,
                index: None,
                old: None,
                since: now,
            });
        }
        let (Some(line), Some((pos, _))) = (&mut self.lyric, track.position()) else {
            return;
        };
        let lyrics = &self.music.lyrics;
        let index = lyrics.partition_point(|l| l.time_ms <= pos).checked_sub(1);
        if index != line.index {
            line.index = index;
            line.old = line.text.take();
            // Empty lines mark instrumental breaks.
            line.text = index.map(|i| match lyrics[i].text.as_str() {
                "" => "♪".to_string(),
                text => text.to_string(),
            });
            line.since = now;
        }
    }

    /// The card in the top left corner. Returns the area used.
    pub fn draw_panel(&self, c: &mut Canvas, app: &App, now: Instant) -> Option<Rect> {
        let track = self.music.track.as_ref()?;
        let rows = 7;
        let cols = art_cols(rows, app);
        let (x, y) = (MARGIN, 1);
        self.draw_art(c, app, Rect::new(x, y, cols, rows), now);
        let mut y = y + rows + 1;
        self.draw_song(c, app, track, x, y, PANEL_W - 2);
        y += 2;
        let start = y;
        if self.draw_progress(c, track, x, y, cols) {
            y += 2;
            if self.has_lyrics() {
                self.draw_lyric(c, Rect::new(x, y, PANEL_W, LYRIC_ROWS), now);
                y += LYRIC_ROWS;
            }
        }
        let bottom = y.max(start);
        c.hit(
            Rect::new(x, 1, PANEL_W, bottom - 1),
            Target::Track(track.url.clone()),
        );
        Some(Rect::new(x - 1, 0, PANEL_W + 2, bottom + 1))
    }

    /// The card in the header, for screens without room beside the page.
    /// Returns the row after it.
    pub fn draw_inline(&self, c: &mut Canvas, app: &App, y: i32, now: Instant) -> Option<i32> {
        let track = self.music.track.as_ref()?;
        let rows = 6;
        let cols = art_cols(rows, app);
        self.draw_art(c, app, Rect::new(0, y, cols, rows), now);
        // The text moves aside for the record.
        let x = cols + record_cols(cols, self.record.at(now)) + 2;
        let w = c.w - x;
        if w >= 8 {
            let has_lyrics = self.has_lyrics();
            let top = y + i32::from(!has_lyrics);
            self.draw_song(c, app, track, x, top, w);
            if self.draw_progress(c, track, x, top + 2, w.min(24)) && has_lyrics {
                self.draw_lyric(c, Rect::new(x, top + 4, w, 2), now);
            }
        }
        c.hit(Rect::new(0, y, c.w, rows), Target::Track(track.url.clone()));
        Some(y + rows)
    }

    fn has_lyrics(&self) -> bool {
        !self.music.lyrics.is_empty()
    }

    fn draw_art(&self, c: &mut Canvas, app: &App, r: Rect, now: Instant) {
        let native = app.images == Images::Native;
        let art = self.cover.as_ref().and_then(|(_, art)| art.as_ref());
        let out = record_cols(r.w, self.record.at(now));
        if out > 0
            && self.flip.is_none()
            && app.images != Images::Unknown
            && let Some(art) = art
        {
            let turn = (now.duration_since(app_epoch()).as_millis() % SPIN.as_millis()) as f32
                / SPIN.as_millis() as f32;
            let frame = (turn * RECORD_FRAMES as f32) as usize % RECORD_FRAMES;
            // The picture is the record's right half, so `out` columns of the
            // full width are twice that share of the picture.
            let share = 2.0 * out as f32 / r.w as f32;
            c.picture(
                Place {
                    pic: art.record[frame].clone(),
                    rect: Rect::new(r.x + r.w, r.y, out, r.h),
                    src: [1.0 - share, 0.0, share, 1.0],
                    slot: Slot::Record,
                },
                native,
            );
        }

        // The flip narrows the old cover to its edge, then widens the new one.
        let (art, w) = match &self.flip {
            Some((at, (_, old))) => {
                let t = now.duration_since(*at).as_secs_f32() / FLIP.as_secs_f32();
                let t = t.clamp(0.0, 1.0);
                let turn = (t * std::f32::consts::PI).cos();
                let art = if t < 0.5 { old.as_ref() } else { art };
                (art, (turn.abs() * r.w as f32).round() as i32)
            }
            None => (art, r.w),
        };
        // An even difference keeps the cover centered.
        let w = (w + (r.w - w) % 2).clamp(1, r.w);
        let rect = Rect::new(r.x + (r.w - w) / 2, r.y, w, r.h);
        match art {
            Some(art) if app.images != Images::Unknown => c.picture(
                Place {
                    pic: art.cover.clone(),
                    rect,
                    src: [0.0, 0.0, 1.0, 1.0],
                    slot: Slot::Cover,
                },
                native,
            ),
            _ => c.fill(rect, theme::BADGE),
        }
    }

    fn draw_song(&self, c: &mut Canvas, app: &App, track: &Track, x: i32, y: i32, w: i32) {
        let mut tx = x;
        if track.playing {
            tx = c.text(tx, y, &equalizer(), Style::new(theme::SECONDARY));
            tx += 1;
        }
        let t = Target::Track(track.url.clone());
        let style = if app.hot(&t) {
            Style::new(theme::LINK).bold().underline()
        } else {
            theme::heading()
        };
        let title = ellipsis(&track.title, x + w - tx);
        c.link(tx, y, &title, style, Some(&track.url), t);
        c.text(x, y + 1, &ellipsis(&track.artist, w), theme::text());
    }

    /// Shown only while playing, like on the site. Returns whether it was.
    fn draw_progress(&self, c: &mut Canvas, track: &Track, x: i32, y: i32, w: i32) -> bool {
        let Some((pos, len)) = track.position().filter(|_| track.playing) else {
            return false;
        };
        bar(c, x, y, w, pos as f64 / len as f64);
        true
    }

    /// The new line slides up from below while the old one leaves at the top.
    fn draw_lyric(&self, c: &mut Canvas, area: Rect, now: Instant) {
        let Some(line) = &self.lyric else { return };
        let t = now.duration_since(line.since).as_secs_f32() / LYRIC_SLIDE.as_secs_f32();
        let t = t.min(1.0);
        let mut show = |text: &Option<String>, offset: f32, opacity: f32| {
            let Some(text) = text else { return };
            let color = mix(theme::BG, theme::TEXT, 0.7 * opacity);
            let mut lines = wrap(text, area.w);
            if lines.len() as i32 > area.h {
                lines.truncate(area.h as usize);
                if let Some(last) = lines.last_mut() {
                    *last = ellipsis(&format!("{last} …"), area.w.max(width("…")));
                }
            }
            for (i, l) in lines.iter().enumerate() {
                let row = i as i32 + (offset * area.h as f32).round() as i32;
                if (0..area.h).contains(&row) {
                    c.text(area.x, area.y + row, l, Style::new(color).italic());
                }
            }
        };
        if t < 1.0 {
            show(&line.old, -t, 1.0 - t);
        }
        show(&line.text, (1.0 - t).powi(2), t);
    }
}

/// Three bouncing bars, drawn with braille dots so they stay thin.
fn equalizer() -> String {
    let ms = app_epoch().elapsed().as_millis() as f32;
    let level = |period: f32, delay: f32| {
        let phase = (ms + delay) / period * std::f32::consts::TAU;
        ((0.625 - 0.375 * phase.cos()) * 4.0).round() as usize
    };
    // Dots for a bar 0 to 4 high, in a cell's left and right columns.
    let left = [0, 0x40, 0x44, 0x46, 0x47];
    let right = [0, 0x80, 0xa0, 0xb0, 0xb8];
    let cell = |dots: u32| char::from_u32(0x2800 + dots).unwrap_or(' ');
    let first = left[level(1100.0, 600.0)] | right[level(1600.0, 300.0)];
    [cell(first), cell(left[level(900.0, 900.0)])]
        .iter()
        .collect()
}

/// Fixed start time for the spin and equalizer animations.
fn app_epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// Columns that make `rows` of art square, at most the 15 the panel allows for.
fn art_cols(rows: i32, app: &App) -> i32 {
    ((rows as f32 * app.cell_ratio).round() as i32).clamp(rows, 15)
}

/// Columns of the record that stick out at slide position `t`.
fn record_cols(art: i32, t: f32) -> i32 {
    ((art / 2) as f32 * t).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_fits_the_widest_art_and_record() {
        assert_eq!(15 + record_cols(15, 1.0), PANEL_W);
        assert_eq!(record_cols(15, 0.0), 0);
    }
}
