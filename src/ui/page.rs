//! The scrolling page: header, quote, experience, projects, links, footer.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::theme::{self, Style};
use super::{SITE_URL, button};
use crate::app::{App, Entry, Target};
use crate::data::{Job, Project};
use crate::term::canvas::{Canvas, Rect, width, wrap};

const WORDMARK: [&str; 3] = [
    "┏━┓┏━╸┏━┓┏┓╻   ╻ ╻┏━┓┏┓╻┏━╸",
    "┗━┓┣╸ ┣━┫┃┗┫   ┗┳┛┣━┫┃┗┫┃╺┓",
    "┗━┛┗━╸╹ ╹╹ ╹    ╹ ╹ ╹╹ ╹┗━┛",
];

/// Width of the section heading column and the gap after it.
const HEADING_W: i32 = 16;
/// Pages narrower than this put headings above their section.
const TWO_COLUMNS_W: i32 = 72;

// UWaterloo BSE, as Unix seconds.
const UNI_START: f64 = 1_756_684_800.0; // 2025-09-01
const UNI_END: f64 = 1_903_824_000.0; // 2030-05-01
/// Term boundaries, marked on the progress bar.
const TERMS: [u32; 13] = [
    1_767_225_600, // 2026-01-01
    1_777_593_600, // 2026-05-01
    1_788_220_800, // 2026-09-01
    1_798_761_600, // 2027-01-01
    1_809_129_600, // 2027-05-01
    1_819_756_800, // 2027-09-01
    1_830_297_600, // 2028-01-01
    1_840_752_000, // 2028-05-01
    1_851_379_200, // 2028-09-01
    1_861_920_000, // 2029-01-01
    1_872_288_000, // 2029-05-01
    1_882_915_200, // 2029-09-01
    1_893_456_000, // 2030-01-01
];

/// Draw the whole page `w` columns wide. `view_h` is the visible height.
pub fn draw(app: &mut App, w: i32, view_h: i32, with_card: bool, now: Instant) -> Canvas {
    let mut c = Canvas::growing(w);
    let mut y = header(&mut c, app, with_card, now) + 2;
    y = quote(&mut c, app, y) + 2;

    let mut rows = Vec::new();
    type Body = fn(&mut Canvas, &App, i32, i32);
    let sections: [(&str, Body); 3] = [
        ("EXPERIENCE", experience),
        ("PROJECTS", projects),
        ("LINKS", links),
    ];
    for (title, body) in sections {
        rows.push(y);
        rule(&mut c, y);
        y += 2;
        let wide = w >= TWO_COLUMNS_W;
        let (x, top) = if wide { (HEADING_W, y) } else { (0, y + 2) };
        body(&mut c, app, x, top);
        // The heading stays in view while its section scrolls.
        let row = if wide {
            y.max(app.scroll + 1).min(c.h - 1)
        } else {
            y
        };
        c.text(0, row, title, Style::new(theme::SECONDARY).bold());
        y = c.h + 2;
    }
    rows.push(y);
    y = y.max(view_h - 3);
    rule(&mut c, y);
    footer(&mut c, app, y + 1);
    app.section_rows = rows;
    c
}

fn rule(c: &mut Canvas, y: i32) {
    c.text(0, y, &"─".repeat(c.w as usize), theme::border());
}

/// Style of a link, blue and underlined while hovered or focused.
fn link_style(app: &App, t: &Target, base: Style) -> Style {
    if app.hot(t) {
        base.color(theme::LINK).underline()
    } else {
        base
    }
}

pub fn link(c: &mut Canvas, app: &App, x: i32, y: i32, label: &str, url: &str) -> i32 {
    let t = Target::Link(url.to_string());
    let style = link_style(app, &t, theme::text());
    c.link(x, y, label, style, Some(url), t)
}

fn header(c: &mut Canvas, app: &App, with_card: bool, now: Instant) -> i32 {
    let data = &app.data;
    let top = 1;
    for (i, row) in WORDMARK.iter().enumerate() {
        c.text(0, top + i as i32, row, Style::new(theme::TEXT_H));
    }
    let place = format!("{} ⦿", data.location);
    let fits = width(WORDMARK[0]) + 2 + width(&place) <= c.w;
    let mut y = top + 3;
    if fits {
        c.text(c.w - width(&place), y - 1, &place, theme::text());
    } else {
        c.text(0, y, &place, theme::text());
        y += 1;
    }
    let email = &data.primary_email;
    let x = link(c, app, 0, y, &email.label, &email.url);
    let x = c.text(x + 2, y, "|", theme::text());
    link(c, app, x + 2, y, "résumé ↗", &format!("{SITE_URL}/resume"));
    y += 2;

    if with_card && let Some(end) = app.card.draw_inline(c, app, y, now) {
        y = end + 1;
    }
    y = adjectives(c, &data.adjectives, y) + 1;
    y = progress(c, app, y) + 1;

    let done = app
        .copied_site
        .is_some_and(|at| now.duration_since(at).as_millis() < 1500);
    let label = format!(
        " {} · {} ",
        SITE_URL.trim_start_matches("https://"),
        if done { "copied ✓" } else { "copy" }
    );
    let x = c.text(0, y, "prefer a browser?", theme::text());
    button(c, app, x + 2, y, &label, Target::CopySite);
    y + 1
}

/// The adjective list, spread across the row when it fits on one.
fn adjectives(c: &mut Canvas, words: &[String], y: i32) -> i32 {
    let sep = Style::new(theme::SECONDARY).bold();
    let mut parts: Vec<(&str, Style)> = vec![("[", sep)];
    for (i, w) in words.iter().enumerate() {
        if i > 0 {
            parts.push(("·", sep));
        }
        parts.push((w, theme::text()));
    }
    parts.push(("]", sep));
    let used: i32 = parts.iter().map(|(s, _)| width(s)).sum();
    let gaps = parts.len() as i32 - 1;
    let (mut x, mut y) = (0, y);
    if used + gaps <= c.w {
        let free = c.w - used;
        for (i, (s, st)) in parts.iter().enumerate() {
            let i = i as i32;
            x = c.text(x, y, s, *st) + free * (i + 1) / gaps - free * i / gaps;
        }
        return y + 1;
    }
    for (s, st) in parts {
        if x > 0 && x + width(s) > c.w {
            (x, y) = (0, y + 1);
        }
        x = c.text(x, y, s, st) + 1;
    }
    y + 1
}

fn progress(c: &mut Canvas, app: &App, y: i32) -> i32 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let part = |t: f64| ((t - UNI_START) / (UNI_END - UNI_START)).clamp(0.0, 1.0);
    let done = part(now);
    let url = "https://uwaterloo.ca/software-engineering/about-software-engineering";
    link(c, app, 0, y, "uwaterloo bse '30", url);
    let pct = format!("{:.8}%", done * 100.0);
    c.text(c.w - width(&pct), y, &pct, theme::text());
    bar(c, 0, y + 1, c.w, done);
    for t in TERMS {
        let x = (part(f64::from(t)) * f64::from(c.w)) as i32;
        // A half-width block leaves a gap that marks the term.
        if let Some(cell) = c.cell_mut(x, y + 1) {
            cell.sym = "▖".into();
        }
    }
    y + 2
}

/// A half-height progress bar.
pub fn bar(c: &mut Canvas, x: i32, y: i32, w: i32, done: f64) {
    let filled = (done * f64::from(w)).round() as i32;
    for i in 0..w {
        let color = if i < filled {
            theme::SECONDARY
        } else {
            theme::BORDER
        };
        c.text(x + i, y, "▄", Style::new(color));
    }
}

fn quote(c: &mut Canvas, app: &App, y: i32) -> i32 {
    let quotes = &app.data.quotes;
    if quotes.is_empty() {
        return y;
    }
    let q = &quotes[app.quote % quotes.len()];
    let mut end = y;
    for line in wrap(&format!("\"{}\"", q.text), c.w - 3) {
        c.text(3, end, &line, Style::new(theme::TEXT_H).italic());
        end += 1;
    }
    c.text(3, end, &format!("— {}", q.author), theme::text());
    end += 1;
    for row in y..end {
        c.text(0, row, "│", theme::border());
    }
    c.hit(Rect::new(0, y, c.w, end - y), Target::Quote);
    end
}

/// Draw badges, wrapping to new rows. Returns the row after them.
pub fn badges(c: &mut Canvas, x: i32, y: i32, w: i32, items: &[String], right: bool) -> i32 {
    let mut rows: Vec<(i32, Vec<&String>)> = Vec::new();
    for item in items {
        let need = width(item) + 2;
        match rows.last_mut() {
            Some((used, row)) if *used + 1 + need <= w => {
                *used += 1 + need;
                row.push(item);
            }
            _ => rows.push((need, vec![item])),
        }
    }
    let mut y = y;
    for (used, row) in rows {
        let mut bx = if right { x + w - used } else { x };
        for item in row {
            bx = c.text(bx, y, &format!(" {item} "), theme::text().on(theme::BADGE)) + 1;
        }
        y += 1;
    }
    y
}

/// A title that opens the entry's dialog. Returns the row after it.
#[allow(clippy::too_many_arguments)]
fn entry_title(
    c: &mut Canvas,
    app: &App,
    area: (i32, i32, i32),
    title: &str,
    url: Option<&str>,
    entry: Entry,
    right: bool,
) -> i32 {
    let (x, mut y, w) = area;
    let t = Target::Entry(entry);
    let style = link_style(app, &t, theme::heading());
    for line in wrap(title, w) {
        let lx = if right { x + w - width(&line) } else { x };
        c.link(lx, y, &line, style, url, t.clone());
        y += 1;
    }
    y
}

fn experience(c: &mut Canvas, app: &App, x: i32, top: i32) {
    let w = c.w - x;
    let beside = w >= 60;
    let jobs = &app.data.jobs;
    let mut y = top;
    for (i, job) in jobs.iter().enumerate() {
        let start = y;
        let dates = format_dates(&job.dates);
        let mut meta_end = y;
        let mut row = |c: &mut Canvas, s: &str, st: Style| {
            c.text(x + 3, meta_end, s, st);
            meta_end += 1;
        };
        let (bx, bw) = if beside {
            row(c, &dates, theme::text());
            row(c, &job.location, theme::dim(0.7));
            (x + 24, w - 24)
        } else {
            row(c, &format!("{dates} · {}", job.location), theme::dim(0.8));
            y += 1;
            (x + 3, w - 3)
        };
        y = entry_title(
            c,
            app,
            (bx, y, bw),
            &job_label(job),
            Some(&job.website),
            Entry::Job(i),
            beside,
        );
        for line in wrap(&job.description, bw) {
            let lx = if beside { bx + bw - width(&line) } else { bx };
            c.text(lx, y, &line, theme::text());
            y += 1;
        }
        y = badges(c, bx, y, bw, &job.technologies, beside).max(meta_end);

        let last = i + 1 == jobs.len();
        let line_end = if last { y } else { y + 1 };
        for row in start + 1..line_end {
            c.text(x, row, "│", theme::border());
        }
        let dot = if job.current { "●" } else { "○" };
        c.text(x, start, dot, Style::new(theme::SECONDARY));
        y += 1;
    }
}

pub fn job_label(job: &Job) -> String {
    format!("{} @ {}", job.title, job.company)
}

fn projects(c: &mut Canvas, app: &App, x: i32, top: i32) {
    let w = c.w - x;
    let (cols, gap) = if w >= 48 { (2, 3) } else { (1, 0) };
    let card_w = (w - gap) / cols;
    let mut y = top;
    for (row, pair) in app.data.projects.chunks(cols as usize).enumerate() {
        let mut end = y;
        for (col, p) in pair.iter().enumerate() {
            let px = x + col as i32 * (card_w + gap);
            let entry = Entry::Project(row * cols as usize + col);
            end = end.max(project(c, app, p, entry, (px, y, card_w)));
        }
        y = end + 1;
    }
}

fn project(c: &mut Canvas, app: &App, p: &Project, entry: Entry, area: (i32, i32, i32)) -> i32 {
    let (x, _, w) = area;
    let mut y = entry_title(c, app, area, &p.title, p.github.as_deref(), entry, false);
    for line in wrap(&p.description, w) {
        c.text(x, y, &line, theme::text());
        y += 1;
    }
    badges(c, x, y, w, &p.technologies, false)
}

fn links(c: &mut Canvas, app: &App, x: i32, y: i32) {
    let socials = &app.data.socials;
    let rows = if c.w - x >= 60 { 2 } else { 4 };
    let col_w = (c.w - x) / (socials.len().div_ceil(rows).max(1) as i32);
    for (i, s) in socials.iter().enumerate() {
        let (col, row) = ((i / rows) as i32, (i % rows) as i32);
        link(c, app, x + col * col_w, y + row, &s.label, &s.url);
    }
}

fn footer(c: &mut Canvas, app: &App, y: i32) {
    let sep = Style::new(theme::SECONDARY).bold();
    let mut x = c.text(0, y, "made with ♥ in Rust", theme::text());
    let items = [
        ("mirrors", format!("{SITE_URL}/mirrors")),
        ("docs ↗", "https://docs.seanyang.ca".to_string()),
        ("notes ↗", "https://brain.seanyang.ca".to_string()),
    ];
    for (label, url) in &items {
        x = c.text(x + 1, y, "·", sep) + 1;
        x = link(c, app, x, y, label, url);
    }
    let ring = |dir: &str| format!("https://se30webring.com?from={SITE_URL}&dir={dir}");
    let webrings = [
        ("SE webring", "https://se-webring.xyz".to_string(), 3),
        ("←", ring("prev"), 1),
        ("SE'30", "https://se30webring.com".to_string(), 1),
        ("→", ring("next"), 0),
    ];
    let w: i32 = webrings.iter().map(|(l, _, gap)| width(l) + gap).sum();
    // Below the other links when the row is too short for both.
    let (mut x, y) = if x + 2 + w <= c.w {
        (c.w - w, y)
    } else {
        (0, y + 1)
    };
    for (label, url, gap) in &webrings {
        x = link(c, app, x, y, label, url) + gap;
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Parse "2026.5" or "2026".
fn parse_date(s: &str) -> Option<(&str, Option<&'static str>)> {
    let (year, month) = s.split_once('.').map_or((s, None), |(y, m)| (y, Some(m)));
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match month {
        None => Some((year, None)),
        Some(m) => {
            let m: usize = m.parse().ok()?;
            Some((year, Some(*MONTHS.get(m.checked_sub(1)?)?)))
        }
    }
}

/// `["2026.5", "2026.8"]` becomes "May – Aug 2026".
pub fn format_dates(dates: &[String]) -> String {
    let show = |s: &str| match parse_date(s) {
        Some((y, Some(m))) => format!("{m} {y}"),
        _ => s.to_string(),
    };
    let (Some(start), Some(end)) = (dates.first(), dates.last()) else {
        return String::new();
    };
    let (start, end) = (start.trim(), end.trim());
    if start == end {
        return show(start);
    }
    match (parse_date(start), parse_date(end)) {
        (Some((y1, Some(m1))), Some((y2, Some(m2)))) if y1 == y2 => format!("{m1} – {m2} {y1}"),
        (Some((y1, _)), Some((y2, _))) if y1 == y2 => y1.to_string(),
        _ => format!("{} – {}", show(start), show(end)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_match_the_site() {
        let f = |d: &[&str]| format_dates(&d.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(f(&["2026.5", "2026.8"]), "May – Aug 2026");
        assert_eq!(f(&["2025.9", "2026.4"]), "Sep 2025 – Apr 2026");
        assert_eq!(f(&["2026.5", "Present"]), "May 2026 – Present");
        assert_eq!(f(&["2026"]), "2026");
        assert_eq!(f(&["2026.13"]), "2026.13");
        assert_eq!(f(&[]), "");
    }
}
