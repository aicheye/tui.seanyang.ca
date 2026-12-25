//! Conway's Game of Life behind the page, ported from the website's
//! `GameOfLife.tsx`. One board cell is two columns by one row.

use std::time::{Duration, Instant};

use rand::Rng;
use tokio::sync::oneshot;

use crate::ui::theme::{self, Rgb, mix};

pub const TICK: Duration = Duration::from_millis(80);
/// Generations run when scoring a starting board.
const SIM_STEPS: usize = 300;
const SEED_BUDGET: Duration = Duration::from_millis(500);
const METHUSELAH_CHANCE: f64 = 0.5;
const FADE: Duration = Duration::from_millis(600);

/// Paint strength multiplier per generation, and the level where it stops showing.
const HUE_DECAY: f32 = 0.85;
const HUE_FLOOR: f32 = 0.03;

/// Small patterns that keep evolving for a long time: R-pentomino, acorn, rabbits.
const METHUSELAHS: [&[(i32, i32)]; 3] = [
    &[(0, 1), (0, 2), (1, 0), (1, 1), (2, 1)],
    &[(0, 1), (1, 3), (2, 0), (2, 1), (2, 4), (2, 5), (2, 6)],
    &[
        (0, 0),
        (0, 4),
        (0, 5),
        (0, 6),
        (1, 0),
        (1, 1),
        (1, 2),
        (1, 5),
        (2, 1),
    ],
];

/// A wrapping grid. Each live cell has a hue vector: direction is the hue and
/// length is how strongly it is painted.
#[derive(Clone, Default)]
struct Board {
    w: usize,
    h: usize,
    live: Vec<bool>,
    hue: Vec<[f32; 2]>,
}

impl Board {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            live: vec![false; w * h],
            hue: vec![[0.0; 2]; w * h],
        }
    }

    fn step(&self) -> Self {
        let (w, h) = (self.w, self.h);
        let mut next = Self::new(w, h);
        for r in 0..h {
            let rows = [(r + h - 1) % h, r, (r + 1) % h];
            for c in 0..w {
                let cols = [(c + w - 1) % w, c, (c + 1) % w];
                let i = r * w + c;
                let mut n = 0;
                let mut sum = [0.0; 2];
                for rr in rows {
                    for cc in cols {
                        let j = rr * w + cc;
                        if j != i && self.live[j] {
                            n += 1;
                            sum[0] += self.hue[j][0];
                            sum[1] += self.hue[j][1];
                        }
                    }
                }
                if n == 3 || (n == 2 && self.live[i]) {
                    next.live[i] = true;
                    // Survivors keep their hue. New cells take their parents' mean.
                    let hue = if self.live[i] {
                        self.hue[i]
                    } else {
                        sum.map(|v| v / 3.0)
                    };
                    next.hue[i] = hue.map(|v| v * HUE_DECAY);
                }
            }
        }
        next
    }

    fn diff(&self, o: &Self) -> usize {
        self.live
            .iter()
            .zip(&o.live)
            .filter(|(a, b)| a != b)
            .count()
    }

    /// Cells still changing after `SIM_STEPS`, ignoring period-2 oscillators.
    fn activity(&self) -> usize {
        let mut a = self.clone();
        let mut b = a.step();
        let mut cur = b.step();
        for _ in 2..SIM_STEPS {
            if cur.diff(&a) == 0 {
                return 0;
            }
            a = b;
            b = cur;
            cur = b.step();
        }
        cur.diff(&a)
    }

    fn random(w: usize, h: usize, density: u8) -> Self {
        let mut rng = rand::thread_rng();
        let mut board = Self::new(w, h);
        let sparsity = f64::from(11 - density);
        let divisor = 200.0 * 25f64.powf((sparsity - 1.0) / 9.0);
        let clusters = ((w * h) as f64 / divisor).floor().max(1.0) as usize;
        let fill = 0.15 + f64::from(density) / 10.0 * 0.35;
        for _ in 0..clusters {
            let (cx, cy) = (rng.gen_range(0.0..w as f64), rng.gen_range(0.0..h as f64));
            let radius: f64 = rng.gen_range(3.0..7.0);
            let reach = radius.ceil() as i32;
            for dr in -reach..=reach {
                for dc in -reach..=reach {
                    if f64::from(dr).hypot(f64::from(dc)) <= radius && rng.gen_bool(fill) {
                        let r = (cy + f64::from(dr)).round();
                        let c = (cx + f64::from(dc)).round();
                        if r >= 0.0 && r < h as f64 && c >= 0.0 && c < w as f64 {
                            board.live[r as usize * w + c as usize] = true;
                        }
                    }
                }
            }
        }
        if rng.gen_bool(METHUSELAH_CHANCE) {
            board.stamp(&mut rng);
        }
        board
    }

    /// Add one methuselah at a random place and orientation.
    fn stamp(&mut self, rng: &mut impl Rng) {
        let pattern = METHUSELAHS[rng.gen_range(0..METHUSELAHS.len())];
        let (flip_r, flip_c, swap): (bool, bool, bool) = rng.r#gen();
        let (r0, c0) = (
            rng.gen_range(0..self.h) as i32,
            rng.gen_range(0..self.w) as i32,
        );
        for &(r, c) in pattern {
            let (r, c) = (if flip_r { -r } else { r }, if flip_c { -c } else { c });
            let (r, c) = if swap { (c, r) } else { (r, c) };
            let rr = (r0 + r).rem_euclid(self.h as i32) as usize;
            let cc = (c0 + c).rem_euclid(self.w as i32) as usize;
            self.live[rr * self.w + cc] = true;
        }
    }

    /// Try random boards until one stays active or the time budget ends.
    fn lively(w: usize, h: usize, density: u8) -> Self {
        let wanted = (w * h / 500).max(15);
        let start = Instant::now();
        let mut best = Self::random(w, h, density);
        let mut score = best.activity();
        while score < wanted && start.elapsed() < SEED_BUDGET {
            let next = Self::random(w, h, density);
            let s = next.activity();
            if s > score {
                (best, score) = (next, s);
            }
        }
        best
    }
}

pub struct Life {
    board: Board,
    seeding: Option<oneshot::Receiver<Board>>,
    /// When the first board appeared.
    shown: Option<Instant>,
    last_step: Instant,
    /// 1 to 10, sparse to dense.
    pub density: u8,
    paint_hue: f32,
    last_painted: Option<usize>,
}

impl Life {
    pub fn new() -> Self {
        Self {
            board: Board::default(),
            seeding: None,
            shown: None,
            last_step: Instant::now(),
            density: 5,
            paint_hue: rand::thread_rng().gen_range(0.0..360.0),
            last_painted: None,
        }
    }

    /// Fit the board to a screen, keeping the cells it already has.
    pub fn resize(&mut self, cols: i32, rows: i32) {
        let (w, h) = ((cols as usize).div_ceil(2).max(1), (rows as usize).max(1));
        let old = std::mem::replace(&mut self.board, Board::new(w, h));
        for r in 0..h.min(old.h) {
            for c in 0..w.min(old.w) {
                self.board.live[r * w + c] = old.live[r * old.w + c];
                self.board.hue[r * w + c] = old.hue[r * old.w + c];
            }
        }
        self.last_painted = None;
        if self.shown.is_none() {
            self.regenerate();
        }
    }

    /// Search for a new board on a worker thread.
    pub fn regenerate(&mut self) {
        let (w, h, density) = (self.board.w, self.board.h, self.density);
        let (tx, rx) = oneshot::channel();
        tokio::task::spawn_blocking(move || {
            // The session may have ended or asked for another board.
            if !tx.is_closed() {
                let _ = tx.send(Board::lively(w, h, density));
            }
        });
        self.seeding = Some(rx);
    }

    pub fn clear(&mut self) {
        self.seeding = None;
        self.board = Board::new(self.board.w, self.board.h);
    }

    pub fn update(&mut self, now: Instant) {
        if let Some(rx) = &mut self.seeding {
            match rx.try_recv() {
                Ok(board) => {
                    self.seeding = None;
                    let (cols, rows) = (self.board.w * 2, self.board.h);
                    self.board = board;
                    self.shown.get_or_insert(now);
                    self.last_step = now;
                    // The screen may have been resized during the search.
                    self.resize(cols as i32, rows as i32);
                }
                Err(oneshot::error::TryRecvError::Closed) => self.seeding = None,
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }
        if now.duration_since(self.last_step) >= TICK {
            self.last_step = now;
            self.board = self.board.step();
        }
    }

    /// Bring the cell at a screen position to life, moving through the rainbow.
    pub fn paint(&mut self, x: i32, y: i32) {
        let (c, r) = (x as usize / 2, y as usize);
        if x < 0 || y < 0 || c >= self.board.w || r >= self.board.h {
            return;
        }
        let i = r * self.board.w + c;
        let hue = self.paint_hue.to_radians();
        self.board.live[i] = true;
        self.board.hue[i] = [hue.cos(), hue.sin()];
        if self.last_painted != Some(i) {
            self.last_painted = Some(i);
            self.paint_hue = (self.paint_hue + 7.0) % 360.0;
        }
        self.shown.get_or_insert_with(Instant::now);
    }

    /// Opacity of the board, which fades in when the first one is ready.
    pub fn opacity(&self, now: Instant) -> f32 {
        self.shown.map_or(0.0, |at| {
            (now.duration_since(at).as_secs_f32() / FADE.as_secs_f32()).min(1.0)
        })
    }

    /// Color of the board at a screen position, or `None` where it is empty.
    pub fn color(&self, x: i32, y: i32) -> Option<Rgb> {
        let i = y as usize * self.board.w + x as usize / 2;
        if !*self.board.live.get(i)? {
            return None;
        }
        let [hx, hy] = self.board.hue[i];
        let strength = hx.hypot(hy).min(1.0);
        if strength <= HUE_FLOOR {
            return Some(theme::LIFE);
        }
        let hue = hy.atan2(hx).to_degrees().rem_euclid(360.0);
        Some(mix(theme::LIFE, hsl(hue, 0.65, 0.82), strength))
    }
}

fn hsl(h: f32, s: f32, l: f32) -> Rgb {
    let a = s * l.min(1.0 - l);
    [0.0, 8.0, 4.0].map(|n: f32| {
        let k = (n + h / 30.0) % 12.0;
        let v = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blinker_oscillates() {
        let mut b = Board::new(7, 7);
        for c in 2..5 {
            b.live[3 * 7 + c] = true;
        }
        let next = b.step();
        assert!(next.live[2 * 7 + 3] && next.live[4 * 7 + 3] && !next.live[3 * 7 + 2]);
        assert_eq!(next.step().live, b.live);
        assert_eq!(b.activity(), 0);
    }

    #[test]
    fn paint_fades_to_the_default_color() {
        let mut life = Life::new();
        life.board = Board::new(6, 6);
        // A 2 by 2 block never changes.
        for (x, y) in [(2, 1), (4, 1), (2, 2), (4, 2)] {
            life.paint(x, y);
        }
        assert_ne!(life.color(2, 1), Some(theme::LIFE));
        for _ in 0..60 {
            life.board = life.board.step();
        }
        assert_eq!(life.color(2, 1), Some(theme::LIFE));
        assert_eq!(life.color(0, 0), None);
    }

    #[test]
    fn hsl_matches_css() {
        assert_eq!(hsl(0.0, 1.0, 0.5), [255, 0, 0]);
        assert_eq!(hsl(120.0, 1.0, 0.5), [0, 255, 0]);
    }
}
