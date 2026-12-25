//! Kitty graphics protocol: <https://sw.kovidgoyal.net/kitty/graphics-protocol/>.

use std::collections::HashMap;
use std::io::Write;

use super::canvas::{Place, Slot};
use super::picture::Picture;

/// Id used only to ask whether the terminal supports the protocol.
pub const QUERY_ID: u32 = 31;
pub const QUERY: &[u8] = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\";

const CHUNK: usize = 4096;
/// Images kept in the terminal before unused ones are freed.
const MAX_IMAGES: usize = 72;
/// Times an image is sent again after the terminal reports an error for it.
const MAX_RESENDS: u8 = 2;

#[derive(PartialEq)]
struct Placed {
    id: u32,
    cells: [i32; 4],
    src: [u32; 4],
}

/// What one terminal has been sent.
#[derive(Default)]
pub struct Graphics {
    frame: u64,
    /// Image id to the last frame that showed it.
    sent: HashMap<u32, u64>,
    errors: HashMap<u32, u8>,
    placed: HashMap<Slot, Placed>,
}

impl Graphics {
    /// Write the changes needed to show exactly `places`.
    pub fn encode(&mut self, places: &[Place], out: &mut Vec<u8>) {
        self.frame += 1;
        for p in places {
            let id = p.pic.id;
            if self.errors.get(&id).is_some_and(|n| *n > MAX_RESENDS) {
                continue;
            }
            if self.sent.insert(id, self.frame).is_none() {
                transmit(&p.pic, out);
            }
            let r = p.rect;
            let next = Placed {
                id,
                cells: [r.x, r.y, r.w, r.h],
                src: p.pic.crop_px(p.src),
            };
            if self.placed.get(&p.slot) == Some(&next) {
                continue;
            }
            let slot = p.slot as u32;
            let [sx, sy, sw, sh] = next.src;
            let _ = write!(
                out,
                "\x1b[{};{}H\x1b_Ga=p,i={id},p={slot},x={sx},y={sy},w={sw},h={sh},c={},r={},z={slot},C=1,q=1\x1b\\",
                r.y + 1,
                r.x + 1,
                r.w,
                r.h,
            );
            if let Some(old) = self.placed.insert(p.slot, next)
                && old.id != id
            {
                unplace(old.id, p.slot, out);
            }
        }
        self.placed.retain(|slot, old| {
            let keep = places.iter().any(|p| p.slot == *slot);
            if !keep {
                unplace(old.id, *slot, out);
            }
            keep
        });
        while self.sent.len() > MAX_IMAGES {
            let Some((&id, &used)) = self.sent.iter().min_by_key(|(_, used)| **used) else {
                break;
            };
            if used == self.frame {
                break;
            }
            self.sent.remove(&id);
            let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
        }
    }

    /// The terminal rejected an image, so send it again if it is still shown.
    pub fn failed(&mut self, id: u32) {
        self.sent.remove(&id);
        self.placed.retain(|_, p| p.id != id);
        *self.errors.entry(id).or_default() += 1;
    }

    /// Remove placements. Used when the screen is cleared.
    pub fn clear(&mut self, out: &mut Vec<u8>) {
        for (slot, p) in self.placed.drain() {
            unplace(p.id, slot, out);
        }
    }

    /// Delete everything this session sent.
    pub fn free(&mut self, out: &mut Vec<u8>) {
        self.placed.clear();
        for (id, _) in self.sent.drain() {
            let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
        }
    }
}

fn unplace(id: u32, slot: Slot, out: &mut Vec<u8>) {
    let _ = write!(out, "\x1b_Ga=d,d=i,i={id},p={},q=2\x1b\\", slot as u32);
}

fn transmit(pic: &Picture, out: &mut Vec<u8>) {
    let mut chunks = pic.png().as_bytes().chunks(CHUNK).peekable();
    let mut head = format!("a=t,f=100,i={},", pic.id);
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        let _ = write!(out, "\x1b_G{head}q=1,m={more};");
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
        head.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::canvas::Rect;
    use std::sync::Arc;

    fn place(pic: &Arc<Picture>, y: i32) -> Place {
        Place {
            pic: pic.clone(),
            rect: Rect::new(2, y, 4, 2),
            src: [0.0, 0.0, 1.0, 1.0],
            slot: Slot::Cover,
        }
    }

    fn encode(g: &mut Graphics, places: &[Place]) -> String {
        let mut out = Vec::new();
        g.encode(places, &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn sends_once_moves_and_removes() {
        let pic = Arc::new(Picture::new(image::RgbaImage::new(8, 8)));
        let mut g = Graphics::default();
        let first = encode(&mut g, &[place(&pic, 0)]);
        assert!(first.contains("a=t,") && first.contains("a=p,"));
        assert_eq!(encode(&mut g, &[place(&pic, 0)]), "");
        let moved = encode(&mut g, &[place(&pic, 3)]);
        assert!(!moved.contains("a=t,") && moved.contains("\x1b[4;3H"));
        assert!(encode(&mut g, &[]).contains("a=d,d=i"));
    }

    #[test]
    fn stops_resending_a_rejected_image() {
        let pic = Arc::new(Picture::new(image::RgbaImage::new(8, 8)));
        let mut g = Graphics::default();
        let mut sends = 0;
        for _ in 0..10 {
            sends += usize::from(encode(&mut g, &[place(&pic, 0)]).contains("a=t,"));
            g.failed(pic.id);
        }
        assert_eq!(sends, usize::from(MAX_RESENDS) + 1);
    }
}
