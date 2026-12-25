//! State of one visitor's page, and how input changes it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::data::music::Listener;
use crate::data::{SiteData, assets, snapshot};
use crate::life::Life;
use crate::term::canvas::{Canvas, Hit};
use crate::term::input::{Key, Mouse};
use crate::ui::{self, card::Card, dialog};

const WHEEL_ROWS: i32 = 3;
const TOAST: Duration = Duration::from_millis(2500);
/// The background stops moving after this long without input, to save traffic.
const LIFE_PAUSE: Duration = Duration::from_secs(600);

/// Something that can be clicked, or focused with Tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Copies the text. The terminal opens it on ctrl+shift+click.
    Link(String),
    /// Copies the song's link.
    Track(String),
    CopySite,
    Quote,
    Entry(Entry),
    LifeClear,
    LifeNew,
    LifeDensity,
    DialogClose,
    DialogPage(usize),
    /// Dialog area that does nothing when clicked.
    Inert,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Job(usize),
    Project(usize),
}

pub struct Dialog {
    pub entry: Entry,
    pub page: usize,
    pub scroll: i32,
    pub max_scroll: i32,
}

/// How images are drawn. Decided by the terminal's replies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Images {
    Unknown,
    Native,
    Blocks,
}

enum Drag {
    Click(Target),
    Density,
    Scrollbar,
    Paint,
}

pub struct App {
    pub cols: i32,
    pub rows: i32,
    /// Cell height divided by cell width, in pixels.
    pub cell_ratio: f32,
    pub images: Images,
    pub data: Arc<SiteData>,
    pub scroll: i32,
    pub max_scroll: i32,
    /// Content rows where each section starts, for the number keys.
    pub section_rows: Vec<i32>,
    pub dialog: Option<Dialog>,
    pub life: Life,
    pub card: Card,
    pub quote: usize,
    pub toast: Option<(String, Instant)>,
    pub copied_site: Option<Instant>,
    /// Text to put on the visitor's clipboard.
    pub clipboard: Option<String>,
    pub quit: bool,
    pub last_input: Instant,
    hits: Vec<Hit>,
    hover: Option<Target>,
    focus: Option<Target>,
    drag: Option<Drag>,
    mouse: (i32, i32),
    _listener: Listener,
}

impl App {
    pub fn new(cols: i32, rows: i32) -> Self {
        crate::data::refresh_if_stale();
        let mut app = Self {
            cols: 0,
            rows: 0,
            cell_ratio: 2.0,
            images: Images::Unknown,
            data: snapshot(),
            scroll: 0,
            max_scroll: 0,
            section_rows: Vec::new(),
            dialog: None,
            life: Life::new(),
            card: Card::default(),
            quote: rand::random::<u32>() as usize,
            toast: None,
            copied_site: None,
            clipboard: None,
            quit: false,
            last_input: Instant::now(),
            hits: Vec::new(),
            hover: None,
            focus: None,
            drag: None,
            mouse: (-1, -1),
            _listener: Listener::new(),
        };
        app.resize(cols, rows);
        app
    }

    pub fn resize(&mut self, cols: i32, rows: i32) {
        (self.cols, self.rows) = (cols, rows);
        self.life.resize(cols, rows);
    }

    pub fn update(&mut self, now: Instant) {
        self.data = snapshot();
        if now.duration_since(self.last_input) < LIFE_PAUSE {
            self.life.update(now);
        }
        if self
            .toast
            .as_ref()
            .is_some_and(|(_, at)| now.duration_since(*at) > TOAST)
        {
            self.toast = None;
        }
        self.card.update(&crate::data::music::current(), now);
    }

    pub fn draw(&mut self, now: Instant) -> Canvas {
        let mut canvas = ui::render(self, now);
        self.hits = std::mem::take(&mut canvas.hits);
        self.hover = self.target_at(self.mouse.0, self.mouse.1);
        canvas
    }

    /// True when the mouse is over `t` or it has keyboard focus.
    pub fn hot(&self, t: &Target) -> bool {
        self.hover.as_ref() == Some(t) || self.focus.as_ref() == Some(t)
    }

    fn target_at(&self, x: i32, y: i32) -> Option<Target> {
        // Later targets are drawn on top.
        self.hits
            .iter()
            .rev()
            .find(|h| h.rect.contains(x, y) && h.clip.contains(x, y))
            .map(|h| h.target.clone())
    }

    fn say(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    fn copy(&mut self, url: &str) {
        let text = url.trim_start_matches("mailto:").to_string();
        self.say(format!("copied {text} · ctrl+shift+click opens links"));
        self.clipboard = Some(text);
    }

    fn activate(&mut self, target: Target) {
        match target {
            Target::Link(url) | Target::Track(url) => self.copy(&url),
            Target::CopySite => {
                self.clipboard = Some(ui::SITE_URL.to_string());
                self.copied_site = Some(Instant::now());
            }
            Target::Quote => self.quote = self.quote.wrapping_add(1),
            Target::Entry(entry) => {
                self.focus = None;
                self.dialog = Some(Dialog {
                    entry,
                    page: 0,
                    scroll: 0,
                    max_scroll: 0,
                });
            }
            Target::LifeClear => self.life.clear(),
            Target::LifeNew => self.life.regenerate(),
            Target::LifeDensity | Target::Inert => {}
            Target::DialogClose => self.close_dialog(),
            Target::DialogPage(page) => self.dialog_page(page),
        }
    }

    fn close_dialog(&mut self) {
        // Focus returns to the entry that opened the dialog.
        self.focus = self.dialog.take().map(|d| Target::Entry(d.entry));
    }

    fn dialog_page(&mut self, page: usize) {
        if let Some(d) = &mut self.dialog
            && page < dialog::page_count(&self.data, d.entry)
        {
            d.page = page;
            d.scroll = 0;
        }
    }

    fn set_density(&mut self, density: i32) {
        let density = density.clamp(1, 10) as u8;
        if density != self.life.density {
            self.life.density = density;
            self.life.regenerate();
        }
    }

    fn scroll_by(&mut self, rows: i32) {
        match &mut self.dialog {
            Some(d) => d.scroll = (d.scroll + rows).clamp(0, d.max_scroll),
            None => self.scroll = (self.scroll + rows).clamp(0, self.max_scroll),
        }
    }

    pub fn key(&mut self, key: Key) {
        self.last_input = Instant::now();
        let page = (self.rows - 3).max(1);
        match key {
            Key::Interrupt | Key::Char('q' | 'Q') => self.quit = true,
            Key::Escape if self.dialog.is_some() => self.close_dialog(),
            Key::Escape => self.focus = None,
            Key::Up | Key::Char('k') => self.scroll_by(-1),
            Key::Down | Key::Char('j') => self.scroll_by(1),
            Key::PageUp | Key::Char('u') => self.scroll_by(-page),
            Key::PageDown | Key::Char('d' | ' ') => self.scroll_by(page),
            Key::Home | Key::Char('g') => self.scroll_by(-10_000),
            Key::End | Key::Char('G') => self.scroll_by(10_000),
            Key::Tab => self.move_focus(1),
            Key::BackTab => self.move_focus(-1),
            Key::Enter => {
                if let Some(t) = self.focus.clone() {
                    self.activate(t);
                }
            }
            Key::Left | Key::Right | Key::Char('h' | 'l' | 'n' | 'p') => {
                let back = matches!(key, Key::Left | Key::Char('h' | 'p'));
                let step = |i: usize| {
                    if back {
                        i.wrapping_sub(1)
                    } else {
                        i.wrapping_add(1)
                    }
                };
                match &self.dialog {
                    Some(d) => self.dialog_page(step(d.page)),
                    None => self.quote = step(self.quote),
                }
            }
            Key::Char(c @ '1'..='4') if self.dialog.is_none() => {
                if let Some(row) = self.section_rows.get(c as usize - '1' as usize) {
                    self.scroll = (*row).clamp(0, self.max_scroll);
                }
            }
            Key::Char('c') => self.life.clear(),
            Key::Char('r') => self.life.regenerate(),
            Key::Char('[') => self.set_density(i32::from(self.life.density) - 1),
            Key::Char(']') => self.set_density(i32::from(self.life.density) + 1),
            Key::Char(_) => {}
        }
    }

    fn move_focus(&mut self, step: i32) {
        let mut stops: Vec<&Hit> = Vec::new();
        for h in &self.hits {
            let skip = matches!(h.target, Target::Inert | Target::LifeDensity)
                || (h.target == Target::DialogClose && h.rect.h > 1);
            if !skip && stops.last().is_none_or(|p| p.target != h.target) {
                stops.push(h);
            }
        }
        if stops.is_empty() {
            return;
        }
        let at = stops
            .iter()
            .position(|h| Some(&h.target) == self.focus.as_ref());
        let next = match at {
            Some(i) => (i as i32 + step).rem_euclid(stops.len() as i32) as usize,
            // Start from what is on screen instead of the top of the page.
            None => stops
                .iter()
                .position(|h| !h.rect.intersect(&h.clip).is_empty())
                .unwrap_or(0),
        };
        let hit = stops[next].clone();
        let (top, bottom) = (hit.clip.y + 2, hit.clip.y + hit.clip.h - 3);
        self.focus = Some(hit.target);
        if hit.clip != hit.rect {
            self.scroll_by((hit.rect.y - top).min(0) + (hit.rect.y - bottom).max(0));
        }
    }

    pub fn mouse(&mut self, kind: Mouse, x: i32, y: i32) {
        self.last_input = Instant::now();
        self.mouse = (x, y);
        let target = self.target_at(x, y);
        match kind {
            Mouse::Wheel(dir) if target == Some(Target::LifeDensity) => {
                self.set_density(i32::from(self.life.density) - dir);
            }
            Mouse::Wheel(dir) => self.scroll_by(dir * WHEEL_ROWS),
            Mouse::Press => {
                self.focus = None;
                self.drag = Some(match target.clone() {
                    Some(Target::LifeDensity) => Drag::Density,
                    Some(t) => Drag::Click(t),
                    None if x == self.cols - 1 && self.max_scroll > 0 => Drag::Scrollbar,
                    None => Drag::Paint,
                });
                self.drag_to(x, y);
            }
            Mouse::Move => self.drag_to(x, y),
            Mouse::Release => {
                if let Some(Drag::Click(pressed)) = self.drag.take()
                    && Some(&pressed) == target.as_ref()
                {
                    self.activate(pressed);
                }
            }
        }
        if let Some(Target::Entry(entry)) = &target {
            // Hovering a title loads its pictures before the click.
            for path in dialog::media(&self.data, *entry) {
                assets::get(&path);
            }
        }
        self.hover = target;
    }

    fn drag_to(&mut self, x: i32, y: i32) {
        match self.drag {
            Some(Drag::Paint) => self.life.paint(x, y),
            Some(Drag::Scrollbar) => {
                let track = (self.rows - 2).max(1);
                self.scroll = (y * self.max_scroll / track).clamp(0, self.max_scroll);
            }
            Some(Drag::Density) => {
                let slider = self.hits.iter().find(|h| h.target == Target::LifeDensity);
                if let Some(h) = slider {
                    self.set_density(x - h.rect.x + 1);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(cols: i32, rows: i32) -> App {
        let mut app = App::new(cols, rows);
        app.images = Images::Blocks;
        app.draw(Instant::now());
        app
    }

    fn find(app: &App, t: &Target) -> (i32, i32) {
        let h = app.hits.iter().find(|h| h.target == *t).expect("target");
        (h.rect.x, h.rect.y)
    }

    fn click(app: &mut App, t: &Target) {
        let (x, y) = find(app, t);
        app.mouse(Mouse::Press, x, y);
        app.mouse(Mouse::Release, x, y);
        app.draw(Instant::now());
    }

    #[tokio::test]
    async fn wheel_scrolls_and_stops_at_the_ends() {
        let mut a = app(80, 24);
        assert!(a.max_scroll > 0);
        a.mouse(Mouse::Wheel(1), 5, 5);
        assert_eq!(a.scroll, WHEEL_ROWS);
        a.mouse(Mouse::Wheel(-1), 5, 5);
        a.mouse(Mouse::Wheel(-1), 5, 5);
        assert_eq!(a.scroll, 0);
        a.key(Key::End);
        assert_eq!(a.scroll, a.max_scroll);
    }

    #[tokio::test]
    async fn entry_opens_pages_and_closes() {
        let mut a = app(160, 200);
        let entry = Entry::Job(1);
        click(&mut a, &Target::Entry(entry));
        assert_eq!(a.dialog.as_ref().unwrap().entry, entry);
        a.key(Key::Right);
        assert_eq!(a.dialog.as_ref().unwrap().page, 1);
        a.key(Key::Left);
        a.key(Key::Left);
        assert_eq!(a.dialog.as_ref().unwrap().page, 0);
        a.draw(Instant::now());
        // Clicking outside the dialog closes it.
        a.mouse(Mouse::Press, 0, 0);
        a.mouse(Mouse::Release, 0, 0);
        assert!(a.dialog.is_none());
    }

    #[tokio::test]
    async fn clicking_a_link_copies_it() {
        let mut a = app(160, 200);
        let url = a.data.socials[0].url.clone();
        click(&mut a, &Target::Link(url.clone()));
        assert_eq!(a.clipboard.take(), Some(url));
    }

    #[tokio::test]
    async fn tab_scrolls_to_the_focused_target() {
        let mut a = app(80, 24);
        for _ in 0..12 {
            a.key(Key::Tab);
            a.draw(Instant::now());
        }
        let focus = a.focus.clone().unwrap();
        let (_, y) = find(&a, &focus);
        assert!(a.scroll > 0 && (0..24).contains(&y), "row {y}");
    }

    #[tokio::test]
    async fn dragging_the_background_paints_it() {
        let mut a = app(160, 50);
        a.mouse(Mouse::Press, 4, 40);
        a.mouse(Mouse::Move, 8, 40);
        assert!(a.life.color(4, 40).is_some() && a.life.color(8, 40).is_some());
        a.mouse(Mouse::Release, 8, 40);
        a.mouse(Mouse::Move, 14, 40);
        assert!(a.life.color(14, 40).is_none());
    }

    #[tokio::test]
    async fn density_slider_follows_the_mouse() {
        let mut a = app(160, 50);
        let (x, y) = find(&a, &Target::LifeDensity);
        a.mouse(Mouse::Press, x + 8, y);
        assert_eq!(a.life.density, 9);
        a.mouse(Mouse::Move, x - 20, y);
        assert_eq!(a.life.density, 1);
    }
}
