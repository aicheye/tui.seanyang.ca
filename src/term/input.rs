//! Parses what a terminal sends: keys, mouse events and query replies.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    Enter,
    Escape,
    Tab,
    BackTab,
    Home,
    End,
    PageUp,
    PageDown,
    /// Ctrl-C or Ctrl-D.
    Interrupt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mouse {
    Press,
    Release,
    Move,
    /// Negative is up.
    Wheel(i32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Key(Key),
    /// Zero-based cell coordinates.
    Mouse(Mouse, i32, i32),
    /// Kitty graphics reply for an image id.
    Graphics(u32, bool),
    /// Cell width and height in pixels.
    CellSize(u32, u32),
    /// Reply to the device attributes query, which every terminal answers.
    Attributes,
    /// The terminal has processed a frame.
    Ack,
}

/// Longest unfinished escape sequence kept between packets.
const MAX_PENDING: usize = 1024;

#[derive(Default)]
pub struct Parser {
    pending: Vec<u8>,
}

impl Parser {
    pub fn feed(&mut self, data: &[u8]) -> Vec<Event> {
        self.pending.extend_from_slice(data);
        let buf = std::mem::take(&mut self.pending);
        let mut events = Vec::new();
        let mut i = 0;
        while i < buf.len() {
            match next(&buf[i..]) {
                Some((used, event)) => {
                    i += used;
                    events.extend(event);
                }
                None => {
                    if buf.len() - i <= MAX_PENDING {
                        self.pending = buf[i..].to_vec();
                    }
                    break;
                }
            }
        }
        events
    }
}

/// One event and its length, or `None` when the sequence is incomplete.
fn next(b: &[u8]) -> Option<(usize, Option<Event>)> {
    let key = |k| Some(Event::Key(k));
    let event = match b[0] {
        0x1b => return escape(b),
        b'\r' | b'\n' => key(Key::Enter),
        b'\t' => key(Key::Tab),
        3 | 4 => key(Key::Interrupt),
        c @ b' '..=b'~' => key(Key::Char(c as char)),
        _ => None,
    };
    Some((1, event))
}

fn escape(b: &[u8]) -> Option<(usize, Option<Event>)> {
    match b.get(1) {
        // A lone Escape key arrives as its own packet.
        None | Some(0x1b) => Some((1, Some(Event::Key(Key::Escape)))),
        Some(b'[') => {
            let len = b[2..].iter().position(|c| (0x40..=0x7e).contains(c))?;
            Some((len + 3, csi(&b[2..2 + len], b[2 + len])))
        }
        Some(b'O') => b.get(2).map(|c| (3, csi(b"", *c))),
        // String sequences end with ESC \ (or BEL for OSC).
        Some(kind @ (b'_' | b'P' | b']')) => {
            let body = &b[2..];
            let end = body
                .windows(2)
                .position(|w| w == b"\x1b\\")
                .map(|n| (n, 2))
                .into_iter()
                .chain(body.iter().position(|c| *c == 7).map(|n| (n, 1)))
                .min()?;
            let event = (*kind == b'_').then(|| graphics(&body[..end.0])).flatten();
            Some((2 + end.0 + end.1, event))
        }
        Some(_) => Some((2, None)),
    }
}

fn numbers(params: &[u8]) -> Vec<u32> {
    params
        .split(|c| *c == b';')
        .map(|p| {
            std::str::from_utf8(p)
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0)
        })
        .collect()
}

fn csi(params: &[u8], end: u8) -> Option<Event> {
    if let Some(mouse) = params.strip_prefix(b"<") {
        return self::mouse(&numbers(mouse), end);
    }
    let n = numbers(params);
    let key = match (end, n[0]) {
        (b'A', _) => Key::Up,
        (b'B', _) => Key::Down,
        (b'C', _) => Key::Right,
        (b'D', _) => Key::Left,
        (b'H', _) | (b'~', 1 | 7) => Key::Home,
        (b'F', _) | (b'~', 4 | 8) => Key::End,
        (b'~', 5) => Key::PageUp,
        (b'~', 6) => Key::PageDown,
        (b'Z', _) => Key::BackTab,
        (b'c', _) => return Some(Event::Attributes),
        (b'n', 0) => return Some(Event::Ack),
        (b't', 6) if n.len() == 3 => return Some(Event::CellSize(n[2], n[1])),
        _ => return None,
    };
    Some(Event::Key(key))
}

fn mouse(n: &[u32], end: u8) -> Option<Event> {
    let &[button, x, y] = n else { return None };
    let kind = match button {
        b if b & 64 != 0 => match b & 3 {
            0 => Mouse::Wheel(-1),
            1 => Mouse::Wheel(1),
            _ => return None,
        },
        b if b & 32 != 0 => Mouse::Move,
        _ if end == b'm' => Mouse::Release,
        // Left button only.
        b if b & 3 == 0 => Mouse::Press,
        _ => return None,
    };
    let cell = |v: u32| v.clamp(1, 10_000) as i32 - 1;
    Some(Event::Mouse(kind, cell(x), cell(y)))
}

fn graphics(body: &[u8]) -> Option<Event> {
    let body = std::str::from_utf8(body.strip_prefix(b"G")?).ok()?;
    let (keys, message) = body.split_once(';')?;
    let id = keys.split(',').find_map(|k| k.strip_prefix("i="))?;
    Some(Event::Graphics(id.parse().ok()?, message == "OK"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(b: &[u8]) -> Vec<Event> {
        Parser::default().feed(b)
    }

    #[test]
    fn keys() {
        assert_eq!(
            parse(b"q\r\x1b[A\x1bOB\x1b[5~\x1b[Z\x03"),
            [
                Key::Char('q'),
                Key::Enter,
                Key::Up,
                Key::Down,
                Key::PageUp,
                Key::BackTab,
                Key::Interrupt,
            ]
            .map(Event::Key)
        );
        assert_eq!(parse(b"\x1b"), [Event::Key(Key::Escape)]);
    }

    #[test]
    fn mouse_events() {
        assert_eq!(
            parse(b"\x1b[<0;3;4M\x1b[<32;4;4M\x1b[<0;4;4m\x1b[<65;1;1M\x1b[<35;9;9M"),
            [
                Event::Mouse(Mouse::Press, 2, 3),
                Event::Mouse(Mouse::Move, 3, 3),
                Event::Mouse(Mouse::Release, 3, 3),
                Event::Mouse(Mouse::Wheel(1), 0, 0),
                Event::Mouse(Mouse::Move, 8, 8),
            ]
        );
    }

    #[test]
    fn replies() {
        assert_eq!(
            parse(b"\x1b_Gi=31;OK\x1b\\\x1b[6;17;8t\x1b[?62;4c\x1b[0n"),
            [
                Event::Graphics(31, true),
                Event::CellSize(8, 17),
                Event::Attributes,
                Event::Ack,
            ]
        );
        assert_eq!(
            parse(b"\x1b_Gi=5;ENOENT:gone\x1b\\"),
            [Event::Graphics(5, false)]
        );
    }

    #[test]
    fn sequence_split_across_packets() {
        let mut p = Parser::default();
        assert_eq!(p.feed(b"\x1b[<0;1"), []);
        assert_eq!(p.feed(b"0;2M"), [Event::Mouse(Mouse::Press, 9, 1)]);
    }

    #[test]
    fn unfinished_sequences_do_not_accumulate() {
        let mut p = Parser::default();
        p.feed(b"\x1b_");
        p.feed(&[b'x'; 5000]);
        assert!(p.pending.is_empty());
    }
}
