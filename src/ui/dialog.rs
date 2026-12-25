//! The dialog a job or project opens: heading, demo pages, text and link.

use super::theme::{self, Style};
use super::{SITE_URL, page};
use crate::app::{App, Entry, Images, Target};
use crate::data::assets::{self, Asset};
use crate::data::{Blurb, Job, Page, SiteData};
use crate::term::canvas::{Canvas, Place, Rect, Slot, width, wrap};
use crate::term::picture::Picture;
use std::sync::{Arc, LazyLock};

const MAX_W: i32 = 70;

/// The parts of a job or project that its dialog shows.
struct Content<'a> {
    title: String,
    meta: Vec<String>,
    logo: Option<&'a str>,
    pages: Vec<Page>,
    details: Option<&'a Blurb>,
    summary: &'a str,
    technologies: &'a [String],
    url: Option<&'a str>,
    slug: String,
}

fn content(data: &SiteData, entry: Entry) -> Option<Content<'_>> {
    let pages = |pages: &[Page], media: &Option<String>| match media {
        _ if !pages.is_empty() => pages.to_vec(),
        Some(_) => vec![Page {
            media: media.clone(),
            ..Page::default()
        }],
        None => Vec::new(),
    };
    Some(match entry {
        Entry::Job(i) => {
            let j = data.jobs.get(i)?;
            Content {
                title: page::job_label(j),
                meta: vec![page::format_dates(&j.dates), j.location.clone()],
                logo: j.logo.as_deref(),
                pages: pages(&j.pages, &j.media),
                details: j.details.as_ref(),
                summary: &j.description,
                technologies: &j.technologies,
                url: Some(&j.website),
                slug: job_slug(&data.jobs, j),
            }
        }
        Entry::Project(i) => {
            let p = data.projects.get(i)?;
            Content {
                title: p.title.clone(),
                meta: Vec::new(),
                logo: None,
                pages: pages(&p.pages, &p.media),
                details: p.details.as_ref(),
                summary: &p.description,
                technologies: &p.technologies,
                url: p.github.as_deref(),
                slug: slugify(&p.title),
            }
        }
    })
}

fn slugify(s: &str) -> String {
    let dashed: String = s
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect();
    dashed.split_whitespace().collect::<Vec<_>>().join("-")
}

/// The site's `?focus=` id. A title held twice at one company gets its start date.
fn job_slug(jobs: &[Job], job: &Job) -> String {
    let base = |j: &Job| format!("{}-{}", slugify(&j.company), slugify(&j.title));
    let slug = base(job);
    if jobs.iter().filter(|j| base(j) == slug).count() < 2 {
        return slug;
    }
    let start = job.dates.first().map_or(String::new(), |d| slugify(d));
    format!("{slug}-{start}")
}

pub fn page_count(data: &SiteData, entry: Entry) -> usize {
    content(data, entry).map_or(0, |c| c.pages.len())
}

/// Every picture the entry's dialog uses.
pub fn media(data: &SiteData, entry: Entry) -> Vec<String> {
    let Some(c) = content(data, entry) else {
        return Vec::new();
    };
    c.logo
        .map(String::from)
        .into_iter()
        .chain(c.pages.into_iter().filter_map(|p| p.media))
        .collect()
}

/// Draw the open dialog over the page.
pub fn draw(c: &mut Canvas, app: &mut App) {
    // The page behind the dialog is darkened and takes no clicks.
    c.shade(theme::OVERLAY, theme::OVERLAY_ALPHA);
    c.hits.clear();
    c.hit(Rect::new(0, 0, c.w, c.h), Target::DialogClose);

    let data = app.data.clone();
    let Some((d, content)) = app
        .dialog
        .as_ref()
        .and_then(|d| Some((d, content(&data, d.entry)?)))
    else {
        app.dialog = None;
        return;
    };
    let w = (c.w - 4).clamp(4, MAX_W);
    let body = draw_body(app, &content, d.page, (w - 6).max(1), c.h);
    let h = (body.h + 2).min(c.h - 2).max(3);
    let frame = Rect::new((c.w - w) / 2, (c.h - h) / 2, w, h);
    let max_scroll = (body.h - (h - 2)).max(0);
    let scroll = d.scroll.min(max_scroll);

    veil(c, &frame);
    c.fill(frame, theme::BG);
    outline(c, &frame);
    c.hit(frame, Target::Inert);
    if max_scroll > 0 {
        let track = h - 2;
        let len = (track * track / body.h).max(1);
        let top = scroll * (track - len) / max_scroll;
        for y in top..top + len {
            c.text(frame.x + w - 1, frame.y + 1 + y, "┃", theme::dim(0.5));
        }
    }
    let view = Rect::new(frame.x + 3, frame.y + 1, w - 6, h - 2);
    c.blit(body, scroll, view);
    c.composite(|_, _| theme::BG);
    if let Some(d) = &mut app.dialog {
        (d.scroll, d.max_scroll) = (scroll, max_scroll);
    }
}

/// Images are drawn over text, so the page's images need their own shading,
/// and any that would cover the dialog are removed.
fn veil(c: &mut Canvas, frame: &Rect) {
    static SHADE: LazyLock<Arc<Picture>> = LazyLock::new(|| {
        let [r, g, b] = theme::OVERLAY;
        let alpha = (theme::OVERLAY_ALPHA * 255.0) as u8;
        let pixel = image::RgbaImage::from_pixel(1, 1, image::Rgba([r, g, b, alpha]));
        Arc::new(Picture::new(pixel))
    });
    c.places.retain(|p| p.rect.intersect(frame).is_empty());
    let Some(first) = c.places.first().map(|p| p.rect) else {
        return;
    };
    let area = c.places.iter().fold(first, |a, p| {
        let (x, y) = (a.x.min(p.rect.x), a.y.min(p.rect.y));
        let right = (a.x + a.w).max(p.rect.x + p.rect.w);
        let bottom = (a.y + a.h).max(p.rect.y + p.rect.h);
        Rect::new(x, y, right - x, bottom - y)
    });
    c.places.push(Place {
        pic: SHADE.clone(),
        rect: area,
        src: [0.0, 0.0, 1.0, 1.0],
        slot: Slot::Veil,
    });
}

fn outline(c: &mut Canvas, r: &Rect) {
    let style = theme::border().on(theme::BG);
    let line = "─".repeat((r.w - 2) as usize);
    c.text(r.x, r.y, &format!("┌{line}┐"), style);
    c.text(r.x, r.y + r.h - 1, &format!("└{line}┘"), style);
    for y in r.y + 1..r.y + r.h - 1 {
        c.text(r.x, y, "│", style);
        c.text(r.x + r.w - 1, y, "│", style);
    }
}

fn draw_body(app: &App, content: &Content, page: usize, w: i32, screen_h: i32) -> Canvas {
    let mut c = Canvas::growing(w);
    let mut y = heading(&mut c, app, content) + 1;

    let current = content.pages.get(page);
    let mut video = false;
    if let Some(path) = current.and_then(|p| p.media.as_deref()) {
        video = assets::is_video(path);
        y = demo(&mut c, app, path, y, screen_h * 6 / 10);
    }
    if content.pages.len() > 1 {
        let caption = current.and_then(|p| p.caption.as_deref()).unwrap_or("");
        pager(&mut c, app, y, page, content.pages.len(), caption);
        y += 2;
    } else if current.is_some() {
        y += 1;
    }

    // A page can have its own text. The entry's is the fallback.
    let blurb = current
        .and_then(|p| p.text.as_ref())
        .or(content.details)
        .map_or(content.summary.to_string(), Blurb::join);
    for line in wrap(&blurb, w) {
        c.text(0, y, &line, theme::text());
        y += 1;
    }
    y += 1;
    if !content.technologies.is_empty() {
        y = page::badges(&mut c, 0, y, w, content.technologies, false) + 1;
    }
    let mut out = |label: &str, url: &str| {
        let t = Target::Link(url.to_string());
        let mut style = Style::new(theme::LINK);
        if app.hot(&t) {
            style = style.underline();
        }
        for line in wrap(label, w) {
            c.link(0, y, &line, style, Some(url), t.clone());
            y += 1;
        }
    };
    if video {
        let url = format!("{SITE_URL}/?focus={}", content.slug);
        out("▶ watch the video on seanyang.ca", &url);
    }
    if let Some(url) = content.url {
        let label = url.trim_start_matches("https://").trim_end_matches('/');
        out(&format!("↗ {label}"), url);
    }
    c
}

fn heading(c: &mut Canvas, app: &App, content: &Content) -> i32 {
    let mut x = 0;
    let mut end = 0;
    if let Some(path) = content.logo.filter(|_| c.w >= 40) {
        let cols = ((3.0 * app.cell_ratio).round() as i32).clamp(3, 8);
        let area = Rect::new(0, 0, cols, 3);
        match assets::get(path) {
            Asset::Ready(pic) if app.images != Images::Unknown => {
                picture(c, app, pic, area, Slot::Logo)
            }
            _ => c.fill(area, theme::BADGE),
        }
        (x, end) = (cols + 2, 3);
    }
    let mut y = 0;
    for line in wrap(&content.title, c.w - x - 5) {
        c.text(x, y, &line, theme::heading());
        y += 1;
    }
    if !content.meta.is_empty() {
        for line in wrap(&content.meta.join(" · "), c.w - x) {
            c.text(x, y, &line, theme::dim(0.8));
            y += 1;
        }
    }
    super::button(c, app, c.w - 3, 0, "×", Target::DialogClose);
    y.max(end)
}

fn picture(c: &mut Canvas, app: &App, pic: Arc<Picture>, rect: Rect, slot: Slot) {
    let place = Place {
        pic,
        rect,
        src: [0.0, 0.0, 1.0, 1.0],
        slot,
    };
    c.picture(place, app.images == Images::Native);
}

/// The demo picture, at most `max_h` rows tall. Returns the row after it.
fn demo(c: &mut Canvas, app: &App, path: &str, y: i32, max_h: i32) -> i32 {
    let asset = assets::get(path);
    let ratio = match &asset {
        Asset::Ready(pic) => pic.img.width() as f32 / pic.img.height() as f32,
        _ => 16.0 / 9.0,
    };
    let full = (c.w as f32 / ratio / app.cell_ratio).round() as i32;
    let h = full.min(max_h).max(1);
    let area = Rect::new(0, y, c.w, h);
    c.fill(area, theme::BADGE);
    let label = match asset {
        Asset::Ready(pic) if app.images != Images::Unknown => {
            let w = ((h as f32 * ratio * app.cell_ratio).round() as i32).clamp(1, c.w);
            let rect = Rect::new((c.w - w) / 2, y, w, h);
            picture(c, app, pic, rect, Slot::Media);
            return y + h;
        }
        Asset::Failed(_) => "demo unavailable",
        _ => "loading demo…",
    };
    let x = ((c.w - width(label)) / 2).max(0);
    c.text(x, y + h / 2, label, theme::text());
    y + h
}

fn pager(c: &mut Canvas, app: &App, y: i32, page: usize, count: usize, caption: &str) {
    let arrow = |c: &mut Canvas, x: i32, label: &str, to: Option<usize>| {
        let Some(to) = to.filter(|t| *t < count) else {
            c.text(x, y, label, theme::border());
            return;
        };
        let t = Target::DialogPage(to);
        let style = if app.hot(&t) {
            Style::new(theme::BG).on(theme::ACCENT)
        } else {
            Style::new(theme::ACCENT)
        };
        c.text(x, y, label, style);
        c.hit(Rect::new(x, y, width(label), 1), t);
    };
    arrow(c, 0, "[ ‹ ]", page.checked_sub(1));
    arrow(c, c.w - 5, "[ › ]", Some(page + 1));
    let total = format!("{} / {count}", page + 1);
    let count_x = c.w - 6 - width(&total);
    c.text(count_x, y, &total, theme::dim(0.6));
    let caption = crate::term::canvas::ellipsis(caption, count_x - 8);
    let x = 6 + (count_x - 6 - width(&caption)) / 2;
    c.text(x, y, &caption, theme::dim(0.8));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_match_the_site() {
        assert_eq!(slugify("Spidey & Armie"), "spidey-armie");
        assert_eq!(
            slugify("aicheye's Combat Tagging"),
            "aicheye-s-combat-tagging"
        );
        assert_eq!(slugify("2026.9"), "2026-9");
    }
}
