//! Draws the page: the website's column, the panels beside it and dialogs.

pub mod card;
pub mod dialog;
mod page;
pub mod theme;

use std::time::Instant;

use crate::app::{App, Target};
use crate::term::canvas::{Canvas, Rect, width};
use theme::mix;

pub const SITE_URL: &str = "https://seanyang.ca";

/// Widest page content.
const CONTENT_W: i32 = 80;
/// Space inside the page column, left and right.
const PAD: i32 = 4;
/// Columns over which the page column fades into the background.
const FADE: i32 = 14;
/// Screens at least this wide show the song and the Game of Life controls
/// beside the page. It leaves 4 columns between them and the content.
const SIDE_PANELS_W: i32 = CONTENT_W + 2 * (card::MARGIN + card::PANEL_W + 4);

const MIN_W: i32 = 30;
const MIN_H: i32 = 8;

const CONTROLS_W: i32 = 23;

/// Draw a frame. Updates the scroll limits in `app`.
pub fn render(app: &mut App, now: Instant) -> Canvas {
    let (w, h) = (app.cols, app.rows);
    if w < MIN_W || h < MIN_H {
        let mut c = Canvas::new(w, h);
        c.text(0, h / 2, "terminal too small", theme::text());
        c.composite(|_, _| theme::BG);
        return c;
    }
    let side = w >= SIDE_PANELS_W;
    // The last column is the scrollbar.
    let content_w = (w - 2).min(CONTENT_W);
    let x = (w - content_w) / 2;
    // The bottom row is the key hints, with a gap above it on tall screens.
    let view_h = h - 1 - i32::from(h >= 30);
    let view = Rect::new(x, 0, content_w, view_h);

    let page = page::draw(app, content_w, view.h, !side, now);
    app.max_scroll = (page.h - view.h).max(0);
    app.scroll = app.scroll.min(app.max_scroll);

    let mut c = Canvas::new(w, h);
    c.blit(page, app.scroll, view);
    scrollbar(&mut c, app);
    status(&mut c, app, view);

    let mut panels = Vec::new();
    if side {
        panels.extend(app.card.draw_panel(&mut c, app, now));
        panels.push(controls(&mut c, app));
    }

    let opacity = app.life.opacity(now);
    c.composite(|cx, cy| {
        let Some(life) = app.life.color(cx, cy) else {
            return theme::BG;
        };
        let column = fade((x - PAD - cx).max(cx - (x + content_w + PAD - 1)), FADE);
        let panel = |p: &Rect| {
            let dx = (p.x - cx).max(cx - (p.x + p.w - 1)).max(0);
            let dy = (p.y - cy).max(cy - (p.y + p.h - 1)).max(0);
            fade(dx.max(dy * 2), 4)
        };
        let clear = panels
            .iter()
            .fold(1.0 - column, |t, p| t * (1.0 - panel(p)));
        mix(theme::BG, life, clear * opacity)
    });

    if app.dialog.is_some() {
        dialog::draw(&mut c, app);
    }
    c.guard_links();
    c
}

/// Surface opacity `d` columns outside its edge.
fn fade(d: i32, over: i32) -> f32 {
    let t = 1.0 - (d.max(0) as f32 / over as f32).min(1.0);
    theme::SURFACE_ALPHA * t * t * (3.0 - 2.0 * t)
}

fn scrollbar(c: &mut Canvas, app: &App) {
    let track = app.rows - 1;
    if app.max_scroll == 0 || track <= 0 {
        return;
    }
    let len = (track * track / (track + app.max_scroll)).max(1);
    let top = (app.scroll * (track - len) + app.max_scroll / 2) / app.max_scroll;
    for y in top..top + len {
        c.text(app.cols - 1, y, "▐", theme::dim(0.5));
    }
}

/// The bottom row: key hints, or a message.
fn status(c: &mut Canvas, app: &App, view: Rect) {
    let y = app.rows - 1;
    let center = |s: &str| view.x + (view.w - width(s)) / 2;
    if let Some((msg, _)) = &app.toast {
        let msg = crate::term::canvas::ellipsis(msg, view.w);
        c.text(center(&msg), y, &msg, theme::Style::new(theme::SECONDARY));
        return;
    }
    let mut hints = Vec::new();
    if let Some(d) = &app.dialog {
        hints.push(("esc", "close"));
        if dialog::page_count(&app.data, d.entry) > 1 {
            hints.push(("←→", "page"));
        }
        if d.max_scroll > 0 {
            hints.push(("↑↓", "scroll"));
        }
    } else {
        hints.extend([
            ("↑↓", "scroll"),
            ("tab", "select"),
            ("enter", "open"),
            ("q", "quit"),
        ]);
    }
    let all: Vec<String> = hints.iter().map(|(k, l)| format!("{k} {l}")).collect();
    let mut x = center(&all.join("   "));
    for (key, label) in hints {
        x = c.text(x, y, key, theme::Style::new(theme::ACCENT));
        x = c.text(x + 1, y, label, theme::dim(0.7)) + 3;
    }
}

/// Game of Life controls in the top right corner. Returns the area used.
fn controls(c: &mut Canvas, app: &App) -> Rect {
    let area = Rect::new(c.w - 3 - CONTROLS_W, 1, CONTROLS_W, 5);
    let right = area.x + area.w;
    let url = "https://en.wikipedia.org/wiki/Conway%27s_Game_of_Life";
    let title = "Conway's Game of Life ↗";
    page::link(c, app, right - width(title), 1, title, url);

    let slider = right - 10;
    c.text(slider - 9, 3, "density", theme::text());
    for i in 0..10 {
        let on = i + 1 == i32::from(app.life.density);
        let color = if i < i32::from(app.life.density) {
            theme::ACCENT
        } else {
            theme::BORDER
        };
        let sym = if on { "●" } else { "━" };
        c.text(slider + i, 3, sym, theme::Style::new(color));
    }
    c.hit(Rect::new(slider, 3, 10, 1), Target::LifeDensity);

    let x = button(c, app, right - 20, 5, "clear", Target::LifeClear);
    button(c, app, x + 1, 5, "regenerate", Target::LifeNew);
    area
}

/// A one-row button. Returns the column after it.
fn button(c: &mut Canvas, app: &App, x: i32, y: i32, label: &str, t: Target) -> i32 {
    let (text, edge) = if app.hot(&t) {
        (theme::heading(), theme::Style::new(theme::ACCENT))
    } else {
        (theme::text(), theme::border())
    };
    let start = x;
    let x = c.text(x, y, "[", edge);
    let x = c.text(x, y, label, text);
    let x = c.text(x, y, "]", edge);
    c.hit(Rect::new(start, y, x - start, 1), t);
    x
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Dialog, Entry, Images};

    fn draw(cols: i32, rows: i32, dialog: Option<Entry>) -> Canvas {
        let mut app = App::new(cols, rows);
        app.images = Images::Blocks;
        app.dialog = dialog.map(|entry| Dialog {
            entry,
            page: 0,
            scroll: 0,
            max_scroll: 0,
        });
        render(&mut app, Instant::now())
    }

    #[tokio::test]
    async fn every_size_renders() {
        for cols in [1, 2, 20, 30, 39, 60, 75, 80, 100, 137, 138, 200, 300] {
            for rows in [1, 2, 8, 24, 60, 120] {
                for dialog in [None, Some(Entry::Job(1)), Some(Entry::Project(0))] {
                    assert_eq!(draw(cols, rows, dialog).w, cols);
                }
            }
        }
    }

    #[tokio::test]
    async fn page_has_every_part_of_the_site() {
        let text = draw(160, 200, None).dump();
        for part in [
            "sean@seanyang.ca",
            "résumé ↗",
            "uwaterloo bse '30",
            "EXPERIENCE",
            "PROJECTS",
            "LINKS",
            "GitHub",
            "Conway's Game of Life",
            "regenerate",
            "SE webring",
        ] {
            assert!(text.contains(part), "missing {part}\n{text}");
        }
    }

    #[tokio::test]
    async fn side_panels_do_not_touch_the_page() {
        let left = card::MARGIN + card::PANEL_W;
        let content = (SIDE_PANELS_W - CONTENT_W) / 2;
        assert!(content - left >= 4);
        assert!(SIDE_PANELS_W - 3 - CONTROLS_W - (content + CONTENT_W) >= 2);
        let narrow = draw(SIDE_PANELS_W - 1, 60, None).dump();
        assert!(!narrow.contains("regenerate"));
    }
}
