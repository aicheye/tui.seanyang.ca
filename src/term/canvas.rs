//! A grid of styled cells, plus the click targets and images drawn on it.

use std::io::Write;
use std::sync::Arc;

use compact_str::CompactString;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::picture::Picture;
use crate::app::Target;
use crate::ui::theme::{self, Rgb};

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const UNDERLINE: u8 = 4;

#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub fg: Rgb,
    /// `None` shows the background behind the text.
    pub bg: Option<Rgb>,
    attrs: u8,
}

impl Style {
    pub fn new(fg: Rgb) -> Self {
        Self {
            fg,
            bg: None,
            attrs: 0,
        }
    }
    pub fn on(mut self, bg: Rgb) -> Self {
        self.bg = Some(bg);
        self
    }
    pub fn color(mut self, fg: Rgb) -> Self {
        self.fg = fg;
        self
    }
    pub fn bold(mut self) -> Self {
        self.attrs |= BOLD;
        self
    }
    pub fn italic(mut self) -> Self {
        self.attrs |= ITALIC;
        self
    }
    pub fn underline(mut self) -> Self {
        self.attrs |= UNDERLINE;
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub sym: CompactString,
    pub fg: Rgb,
    pub bg: Option<Rgb>,
    attrs: u8,
    /// OSC 8 hyperlink.
    link: Option<Arc<str>>,
    /// Right half of the double-width character in the cell before it.
    cont: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            sym: CompactString::const_new(" "),
            fg: theme::TEXT,
            bg: None,
            attrs: 0,
            link: None,
            cont: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let w = (self.x + self.w).min(o.x + o.w) - x;
        let h = (self.y + self.h).min(o.y + o.h) - y;
        Rect::new(x, y, w.max(0), h.max(0))
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    fn shift(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

/// A clickable area.
#[derive(Clone, Debug)]
pub struct Hit {
    pub rect: Rect,
    /// The part of the screen this target scrolls inside.
    pub clip: Rect,
    pub target: Target,
}

/// Placement ids. Each slot holds at most one image at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    Record = 1,
    Cover,
    Veil,
    Logo,
    Media,
}

/// An image on the canvas, sized in cells.
#[derive(Clone)]
pub struct Place {
    pub pic: Arc<Picture>,
    pub rect: Rect,
    /// Part of the picture shown: x, y, width, height as fractions.
    pub src: [f32; 4],
    pub slot: Slot,
}

impl Place {
    fn clip(mut self, to: &Rect) -> Option<Place> {
        let r = self.rect;
        let v = r.intersect(to);
        if v.is_empty() {
            return None;
        }
        let (sw, sh) = (self.src[2] / r.w as f32, self.src[3] / r.h as f32);
        self.src = [
            self.src[0] + (v.x - r.x) as f32 * sw,
            self.src[1] + (v.y - r.y) as f32 * sh,
            v.w as f32 * sw,
            v.h as f32 * sh,
        ];
        self.rect = v;
        Some(self)
    }
}

pub struct Canvas {
    pub w: i32,
    pub h: i32,
    /// Adds rows when something is drawn below the last one.
    grow: bool,
    cells: Vec<Cell>,
    pub hits: Vec<Hit>,
    pub places: Vec<Place>,
}

impl Canvas {
    pub fn new(w: i32, h: i32) -> Self {
        Self {
            w,
            h,
            grow: false,
            cells: vec![Cell::default(); (w * h) as usize],
            hits: Vec::new(),
            places: Vec::new(),
        }
    }

    /// A canvas as tall as what is drawn on it.
    pub fn growing(w: i32) -> Self {
        Self {
            grow: true,
            ..Self::new(w, 0)
        }
    }

    pub fn grow_to(&mut self, h: i32) {
        if h > self.h {
            self.cells.resize((self.w * h) as usize, Cell::default());
            self.h = h;
        }
    }

    pub fn cell_mut(&mut self, x: i32, y: i32) -> Option<&mut Cell> {
        if x < 0 || y < 0 || x >= self.w {
            return None;
        }
        if self.grow {
            self.grow_to(y + 1);
        }
        self.cells.get_mut((y * self.w + x) as usize)
    }

    /// Draw one line of text. Returns the column after it.
    pub fn text(&mut self, x: i32, y: i32, s: &str, style: Style) -> i32 {
        self.put(x, y, s, style, None)
    }

    fn put(&mut self, mut x: i32, y: i32, s: &str, st: Style, link: Option<&Arc<str>>) -> i32 {
        for g in s.graphemes(true) {
            // Titles and lyrics come from the network, so escape codes are dropped.
            let w = g.width().min(2) as i32;
            if w == 0 || g.chars().any(char::is_control) {
                continue;
            }
            if x + w <= self.w {
                for i in 0..w {
                    if let Some(c) = self.cell_mut(x + i, y) {
                        *c = Cell {
                            sym: CompactString::new(if i == 0 { g } else { "" }),
                            fg: st.fg,
                            bg: st.bg.or(c.bg),
                            attrs: st.attrs,
                            link: link.cloned(),
                            cont: i > 0,
                        };
                    }
                }
            }
            x += w;
        }
        x
    }

    /// Clickable text. `url` also makes it a terminal hyperlink.
    pub fn link(
        &mut self,
        x: i32,
        y: i32,
        s: &str,
        st: Style,
        url: Option<&str>,
        target: Target,
    ) -> i32 {
        let url: Option<Arc<str>> = url.map(|u| u.replace(char::is_control, "").into());
        let end = self.put(x, y, s, st, url.as_ref());
        self.hit(Rect::new(x, y, end - x, 1), target);
        end
    }

    pub fn hit(&mut self, rect: Rect, target: Target) {
        self.hits.push(Hit {
            rect,
            clip: rect,
            target,
        });
    }

    pub fn fill(&mut self, r: Rect, bg: Rgb) {
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                if let Some(c) = self.cell_mut(x, y) {
                    *c = Cell {
                        bg: Some(bg),
                        ..Cell::default()
                    };
                }
            }
        }
    }

    /// Show a picture, as a real image or as half-block characters.
    pub fn picture(&mut self, p: Place, native: bool) {
        let r = p.rect;
        if r.is_empty() {
            return;
        }
        if native {
            if self.grow {
                self.grow_to(r.y + r.h);
            }
            self.places.push(p);
            return;
        }
        let img = p.pic.scaled(r.w as u32, r.h as u32 * 2, p.src);
        for y in 0..r.h {
            for x in 0..r.w {
                let px = |dy: i32| {
                    let p = img.get_pixel(x as u32, (y * 2 + dy) as u32).0;
                    (p[3] >= 128).then_some([p[0], p[1], p[2]])
                };
                let (sym, fg, bg) = match (px(0), px(1)) {
                    (Some(t), b) => ("▀", t, b),
                    (None, Some(b)) => ("▄", b, None),
                    (None, None) => continue,
                };
                if let Some(c) = self.cell_mut(r.x + x, r.y + y) {
                    *c = Cell {
                        sym: CompactString::const_new(sym),
                        fg,
                        bg,
                        ..Cell::default()
                    };
                }
            }
        }
    }

    /// Copy `src`, starting at its row `from`, into `dest`.
    pub fn blit(&mut self, src: Canvas, from: i32, dest: Rect) {
        for y in 0..dest.h.min(src.h - from) {
            for x in 0..dest.w.min(src.w) {
                if let Some(c) = self.cell_mut(dest.x + x, dest.y + y) {
                    *c = src.cells[((from + y) * src.w + x) as usize].clone();
                }
            }
        }
        let (dx, dy) = (dest.x, dest.y - from);
        self.hits.extend(src.hits.into_iter().map(|h| Hit {
            rect: h.rect.shift(dx, dy),
            clip: dest,
            target: h.target,
        }));
        self.places
            .extend(src.places.into_iter().filter_map(|mut p| {
                p.rect = p.rect.shift(dx, dy);
                p.clip(&dest)
            }));
    }

    /// Fill in every background that was left open.
    pub fn composite(&mut self, bg: impl Fn(i32, i32) -> Rgb) {
        for y in 0..self.h {
            for x in 0..self.w {
                let c = &mut self.cells[(y * self.w + x) as usize];
                c.bg.get_or_insert_with(|| bg(x, y));
            }
        }
    }

    /// Draw `color` over the whole canvas at opacity `t`.
    pub fn shade(&mut self, color: Rgb, t: f32) {
        for c in &mut self.cells {
            c.fg = theme::mix(c.fg, color, t);
            c.bg = c.bg.map(|b| theme::mix(b, color, t));
        }
    }

    /// Ghostty's URL matcher extends into spaces after a link, so the first
    /// one becomes a no-break space.
    pub fn guard_links(&mut self) {
        for i in 1..self.cells.len() {
            if self.cells[i - 1].link.is_some()
                && self.cells[i].link.is_none()
                && self.cells[i].sym == " "
            {
                self.cells[i].sym = CompactString::const_new("\u{a0}");
            }
        }
    }

    /// Write the cells that differ from `prev`, or all of them.
    pub fn encode(&self, prev: Option<&Canvas>, out: &mut Vec<u8>) {
        let prev = prev.filter(|p| p.w == self.w && p.h == self.h);
        let mut pen: Option<(Rgb, Rgb, u8)> = None;
        let mut link: Option<&Arc<str>> = None;
        for y in 0..self.h {
            // Column the terminal cursor is at, if it is on this row.
            let mut cursor = -1;
            let mut x = 0;
            while x < self.w {
                let i = (y * self.w + x) as usize;
                let c = &self.cells[i];
                let w = 1 + i32::from(x + 1 < self.w && self.cells[i + 1].cont);
                let n = i + w as usize;
                let same = prev.is_some_and(|p| p.cells[i..n] == self.cells[i..n]);
                if same {
                    x += w;
                    continue;
                }
                if cursor != x {
                    let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
                }
                let bg = c.bg.unwrap_or(theme::BG);
                if pen != Some((c.fg, bg, c.attrs)) {
                    write_pen(out, pen, c.fg, bg, c.attrs);
                    pen = Some((c.fg, bg, c.attrs));
                }
                if link != c.link.as_ref() {
                    match &c.link {
                        Some(u) => {
                            let _ = write!(out, "\x1b]8;id={:08x};{u}\x07", hash(u));
                        }
                        None => out.extend_from_slice(b"\x1b]8;;\x07"),
                    }
                    link = c.link.as_ref();
                }
                out.extend_from_slice(if c.sym.is_empty() {
                    b" "
                } else {
                    c.sym.as_bytes()
                });
                // Terminals disagree on some wide characters, so move explicitly.
                x += w;
                cursor = if w == 1 && c.sym.len() <= 3 { x } else { -1 };
            }
        }
        if link.is_some() {
            out.extend_from_slice(b"\x1b]8;;\x07");
        }
        if pen.is_some() {
            out.extend_from_slice(b"\x1b[0m");
        }
    }

    #[cfg(test)]
    pub fn row(&self, y: i32) -> String {
        (0..self.w)
            .map(|x| self.cells[(y * self.w + x) as usize].sym.as_str())
            .collect()
    }

    #[cfg(test)]
    pub fn dump(&self) -> String {
        (0..self.h)
            .map(|y| self.row(y).trim_end().to_string() + "\n")
            .collect()
    }
}

fn write_pen(out: &mut Vec<u8>, old: Option<(Rgb, Rgb, u8)>, fg: Rgb, bg: Rgb, attrs: u8) {
    let reset = old.is_none_or(|(_, _, a)| a != attrs);
    if reset {
        out.extend_from_slice(b"\x1b[0");
        for (bit, code) in [(BOLD, b";1"), (ITALIC, b";3"), (UNDERLINE, b";4")] {
            if attrs & bit != 0 {
                out.extend_from_slice(code);
            }
        }
        out.push(b'm');
    }
    if reset || old.is_some_and(|(f, _, _)| f != fg) {
        let _ = write!(out, "\x1b[38;2;{};{};{}m", fg[0], fg[1], fg[2]);
    }
    if reset || old.is_some_and(|(_, b, _)| b != bg) {
        let _ = write!(out, "\x1b[48;2;{};{};{}m", bg[0], bg[1], bg[2]);
    }
}

/// FNV-1a. A stable id lets terminals treat a wrapped link as one link.
fn hash(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

pub fn width(s: &str) -> i32 {
    s.width() as i32
}

/// Word-wrap to `max` columns, splitting words longer than a line.
pub fn wrap(text: &str, max: i32) -> Vec<String> {
    let max = max.max(2);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && width(&line) + 1 + width(word) > max {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        for g in word.graphemes(true) {
            if width(&line) + width(g) > max {
                lines.push(std::mem::take(&mut line));
            }
            line.push_str(g);
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// Cut to `max` columns, ending in `…` when something was removed.
pub fn ellipsis(s: &str, max: i32) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    let mut out = String::new();
    for g in s.graphemes(true) {
        if width(&out) + width(g) + 1 > max {
            break;
        }
        out.push_str(g);
    }
    out + "…"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_and_splits_long_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefgh ij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(ellipsis("Miss The Rage", 8), "Miss Th…");
        assert_eq!(ellipsis("日本語の歌", 6), "日本…");
    }

    #[test]
    fn drops_escape_codes_from_text() {
        let mut c = Canvas::new(10, 1);
        c.text(0, 0, "a\x1b[2Jb", Style::new(theme::TEXT));
        assert_eq!(c.row(0).trim_end(), "a[2Jb");
        let mut out = Vec::new();
        c.link(
            0,
            0,
            "x",
            Style::new(theme::TEXT),
            Some("https://a\x07b"),
            Target::Track("".into()),
        );
        c.encode(None, &mut out);
        assert!(String::from_utf8(out).unwrap().contains(";https://ab\x07"));
    }

    #[test]
    fn unchanged_canvas_writes_nothing() {
        let mut a = Canvas::new(8, 2);
        a.text(0, 0, "日本", Style::new(theme::TEXT));
        let mut out = Vec::new();
        a.encode(Some(&a), &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn replacing_a_wide_character_rewrites_both_cells() {
        let st = Style::new(theme::TEXT);
        let (mut a, mut b) = (Canvas::new(4, 1), Canvas::new(4, 1));
        a.text(0, 0, "日x", st);
        b.text(0, 0, "a x", st);
        let mut out = Vec::new();
        b.encode(Some(&a), &mut out);
        assert!(String::from_utf8(out).unwrap().contains("a "));
    }

    #[test]
    fn blit_clips_images_to_the_viewport() {
        let pic = Arc::new(Picture::new(image::RgbaImage::new(10, 10)));
        let mut page = Canvas::growing(20);
        page.picture(
            Place {
                pic,
                rect: Rect::new(0, 0, 10, 10),
                src: [0.0, 0.0, 1.0, 1.0],
                slot: Slot::Cover,
            },
            true,
        );
        let mut screen = Canvas::new(20, 5);
        screen.blit(page, 4, Rect::new(0, 0, 20, 5));
        let p = &screen.places[0];
        assert_eq!(p.rect, Rect::new(0, 0, 10, 5));
        assert!((p.src[1] - 0.4).abs() < 1e-6 && (p.src[3] - 0.5).abs() < 1e-6);
    }
}
