//! Colors from the website's `globals.css`.

pub use crate::term::canvas::Style;

pub type Rgb = [u8; 3];

pub const TEXT: Rgb = [0x6b, 0x55, 0x45];
pub const TEXT_H: Rgb = [0x3b, 0x20, 0x10];
pub const BG: Rgb = [0xfd, 0xf6, 0xe3];
pub const BORDER: Rgb = [0xd6, 0xcf, 0xb8];
pub const ACCENT: Rgb = [0xd1, 0x6d, 0x3e];
pub const SECONDARY: Rgb = [0x77, 0x93, 0x4d];
pub const LINK: Rgb = [0x26, 0x8b, 0xd2];
pub const BADGE: Rgb = [0xee, 0xe8, 0xd5];
/// Color of a live Game of Life cell.
pub const LIFE: Rgb = [0xea, 0xe3, 0xcd];
/// Drawn over the page while a dialog is open.
pub const OVERLAY: Rgb = [59, 32, 16];
pub const OVERLAY_ALPHA: f32 = 0.45;
/// Opacity of the page column over the background.
pub const SURFACE_ALPHA: f32 = 0.8;

/// `a` with `b` drawn over it at opacity `t`.
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
}

pub fn text() -> Style {
    Style::new(TEXT)
}

pub fn heading() -> Style {
    Style::new(TEXT_H).bold()
}

pub fn border() -> Style {
    Style::new(BORDER)
}

/// Secondary text, at the opacity the site uses for it.
pub fn dim(opacity: f32) -> Style {
    Style::new(mix(BG, TEXT, opacity))
}
