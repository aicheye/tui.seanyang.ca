//! SSH server. Each connection's shell runs one [`App`] in its own task.

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use russh::server::{Auth, Config, Handler, Msg, Server, Session};
use russh::{Channel, ChannelId, ChannelMsg, ChannelReadHalf, Pty};
use tokio::io::AsyncWriteExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::{interval, timeout};

use crate::app::{App, Images};
use crate::life::TICK;
use crate::term::canvas::Canvas;
use crate::term::input::{Event, Parser};
use crate::term::kitty::{self, Graphics};

const MAX_SESSIONS: usize = 100;
/// Sessions without input for this long are closed.
const IDLE_LIMIT: Duration = Duration::from_secs(3600);
/// Terminals that answer no queries within this time get half-block images.
const QUERY_WAIT: Duration = Duration::from_millis(1500);
/// Frames sent ahead of the terminal's confirmations.
const MAX_UNCONFIRMED: u32 = 6;
const CONFIRM_WAIT: Duration = Duration::from_secs(3);
/// The client chooses its size, so limit what one session can allocate.
const MAX_COLS: u32 = 500;
const MAX_ROWS: u32 = 200;

/// Alternate screen, no cursor, all mouse events in SGR format.
const ENTER: &[u8] = b"\x1b[?1049h\x1b[?25l\x1b[?1003h\x1b[?1006h";
const MOUSE_OFF: &[u8] = b"\x1b[?1006l\x1b[?1003l";
const LEAVE: &[u8] = b"\x1b[0m\x1b[?1049l\x1b[?25h";
/// Ask for the cell size in pixels, then device attributes.
const QUERIES: &[u8] = b"\x1b[16t\x1b[c";
/// Status report. The reply means everything before it was processed.
const CONFIRM: &[u8] = b"\x1b[5n";
const SYNC_START: &[u8] = b"\x1b[?2026h";
const SYNC_END: &[u8] = b"\x1b[?2026l";

pub async fn run(config: Config, port: u16) -> std::io::Result<()> {
    let mut server = Listener {
        slots: Arc::new(Semaphore::new(MAX_SESSIONS)),
    };
    tracing::info!("listening on 0.0.0.0:{port}");
    server
        .run_on_address(Arc::new(config), ("0.0.0.0", port))
        .await
}

struct Listener {
    slots: Arc<Semaphore>,
}

impl Server for Listener {
    type Handler = Client;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Client {
        Client {
            slots: self.slots.clone(),
        }
    }
}

struct Client {
    slots: Arc<Semaphore>,
}

impl Handler for Client {
    type Error = russh::Error;

    async fn auth_none(&mut self, _: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        _: &mut Session,
    ) -> Result<bool, Self::Error> {
        let Ok(slot) = self.slots.clone().try_acquire_owned() else {
            tracing::warn!("{MAX_SESSIONS} sessions open, refusing another");
            return Ok(false);
        };
        tokio::spawn(serve(channel, slot));
        Ok(true)
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        _: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)
    }
}

/// Terminal size in cells, and the cell's height over width when known.
struct Size {
    cols: i32,
    rows: i32,
    ratio: Option<f32>,
}

impl Size {
    fn new(cols: u32, rows: u32, px_w: u32, px_h: u32) -> Self {
        let (cols, rows) = if cols == 0 || rows == 0 {
            (80, 24)
        } else {
            (cols, rows)
        };
        Self {
            ratio: cell_ratio(px_w as f32 / cols as f32, px_h as f32 / rows as f32),
            cols: cols.min(MAX_COLS) as i32,
            rows: rows.min(MAX_ROWS) as i32,
        }
    }
}

fn cell_ratio(w: f32, h: f32) -> Option<f32> {
    (w >= 1.0 && h >= 1.0).then(|| (h / w).clamp(1.0, 4.0))
}

/// Wait for the shell request that follows the terminal's size.
async fn shell_size(input: &mut ChannelReadHalf) -> Option<Size> {
    let mut size = Size::new(80, 24, 0, 0);
    loop {
        match input.wait().await? {
            ChannelMsg::RequestPty {
                col_width,
                row_height,
                pix_width,
                pix_height,
                ..
            } => size = Size::new(col_width, row_height, pix_width, pix_height),
            ChannelMsg::RequestShell { .. } => return Some(size),
            ChannelMsg::Exec { .. } | ChannelMsg::Close => return None,
            _ => {}
        }
    }
}

async fn serve(channel: Channel<Msg>, _slot: OwnedSemaphorePermit) {
    let (mut input, output) = channel.split();
    let Ok(Some(size)) = timeout(Duration::from_secs(30), shell_size(&mut input)).await else {
        let _ = output.close().await;
        return;
    };
    tracing::info!("session opened, {}x{}", size.cols, size.rows);

    // One frame can wait while another is written, so slow links skip frames.
    let (frames, mut queue) = mpsc::channel::<Vec<u8>>(1);
    let mut writer = output.make_writer();
    let mut writing = tokio::spawn(async move {
        while let Some(frame) = queue.recv().await {
            if writer.write_all(&frame).await.is_err() {
                break;
            }
        }
    });

    let mut terminal = Terminal::new(size, frames);
    if terminal.run(&mut input).await.is_ok() {
        terminal.leave(&mut input).await;
    }
    drop(terminal);
    // A vanished client never reads again, so its writer would wait forever.
    if timeout(Duration::from_secs(2), &mut writing).await.is_err() {
        writing.abort();
    }
    let _ = output.exit_status(0).await;
    let _ = output.close().await;
    tracing::info!("session closed");
}

/// The visitor disconnected.
struct Gone;

struct Terminal {
    app: App,
    frames: mpsc::Sender<Vec<u8>>,
    parser: Parser,
    graphics: Graphics,
    /// What the terminal shows now, or `None` when it needs a full redraw.
    shown: Option<Canvas>,
    clear: bool,
    /// Set by the graphics query's reply, used once device attributes arrive.
    native_images: bool,
    started: Instant,
    unconfirmed: u32,
    last_confirm: Instant,
}

impl Terminal {
    fn new(size: Size, frames: mpsc::Sender<Vec<u8>>) -> Self {
        let mut app = App::new(size.cols, size.rows);
        app.cell_ratio = size.ratio.unwrap_or(app.cell_ratio);
        Self {
            app,
            frames,
            parser: Parser::default(),
            graphics: Graphics::default(),
            shown: None,
            clear: false,
            native_images: false,
            started: Instant::now(),
            unconfirmed: 0,
            last_confirm: Instant::now(),
        }
    }

    async fn run(&mut self, input: &mut ChannelReadHalf) -> Result<(), Gone> {
        self.send([ENTER, kitty::QUERY, QUERIES].concat()).await?;
        let mut tick = interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        while !self.app.quit {
            tokio::select! {
                msg = input.wait() => self.receive(msg.ok_or(Gone)?)?,
                _ = tick.tick() => {
                    let now = Instant::now();
                    if self.app.images == Images::Unknown && now - self.started > QUERY_WAIT {
                        self.app.images = Images::Blocks;
                    }
                    if now - self.app.last_input > IDLE_LIMIT {
                        self.app.quit = true;
                    }
                    self.app.update(now);
                }
            }
            self.draw()?;
        }
        Ok(())
    }

    fn receive(&mut self, msg: ChannelMsg) -> Result<(), Gone> {
        match msg {
            ChannelMsg::Data { data } => {
                for event in self.parser.feed(&data) {
                    self.event(event);
                }
            }
            ChannelMsg::WindowChange {
                col_width,
                row_height,
                pix_width,
                pix_height,
            } => {
                let size = Size::new(col_width, row_height, pix_width, pix_height);
                self.app.cell_ratio = size.ratio.unwrap_or(self.app.cell_ratio);
                self.app.resize(size.cols, size.rows);
                self.shown = None;
                self.clear = true;
            }
            ChannelMsg::Eof | ChannelMsg::Close => return Err(Gone),
            _ => {}
        }
        Ok(())
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Key(key) => self.app.key(key),
            Event::Mouse(kind, x, y) => self.app.mouse(kind, x, y),
            Event::Graphics(kitty::QUERY_ID, ok) => self.native_images = ok,
            Event::Graphics(id, false) => self.graphics.failed(id),
            Event::Graphics(_, true) => {}
            Event::CellSize(w, h) => {
                if let Some(ratio) = cell_ratio(w as f32, h as f32) {
                    self.app.cell_ratio = ratio;
                }
            }
            Event::Attributes if self.app.images == Images::Unknown => {
                self.app.images = if self.native_images {
                    Images::Native
                } else {
                    Images::Blocks
                };
            }
            Event::Attributes => {}
            Event::Ack => {
                self.unconfirmed = self.unconfirmed.saturating_sub(1);
                self.last_confirm = Instant::now();
            }
        }
    }

    /// Send a frame, unless the terminal is still behind on earlier ones.
    fn draw(&mut self) -> Result<(), Gone> {
        let now = Instant::now();
        if self.unconfirmed >= MAX_UNCONFIRMED && now - self.last_confirm < CONFIRM_WAIT {
            return Ok(());
        }
        let slot = match self.frames.try_reserve() {
            Ok(slot) => slot,
            Err(mpsc::error::TrySendError::Full(())) => return Ok(()),
            Err(mpsc::error::TrySendError::Closed(())) => return Err(Gone),
        };
        let canvas = self.app.draw(now);
        let mut body = Vec::new();
        if std::mem::take(&mut self.clear) {
            self.graphics.clear(&mut body);
            body.extend_from_slice(b"\x1b[0m\x1b[2J");
        }
        canvas.encode(self.shown.as_ref(), &mut body);
        self.graphics.encode(&canvas.places, &mut body);
        if let Some(text) = self.app.clipboard.take() {
            let text = base64::engine::general_purpose::STANDARD.encode(text);
            body.extend_from_slice(format!("\x1b]52;c;{text}\x07").as_bytes());
        }
        self.shown = Some(canvas);
        if !body.is_empty() {
            if self.unconfirmed == 0 {
                self.last_confirm = now;
            }
            self.unconfirmed = (self.unconfirmed + 1).min(MAX_UNCONFIRMED);
            slot.send([SYNC_START, &body, SYNC_END, CONFIRM].concat());
        }
        Ok(())
    }

    async fn send(&self, bytes: Vec<u8>) -> Result<(), Gone> {
        timeout(Duration::from_secs(2), self.frames.send(bytes))
            .await
            .map_err(|_| Gone)?
            .map_err(|_| Gone)
    }

    /// Restore the terminal. Mouse events and replies already on their way are
    /// read here, because the visitor's shell would print them.
    async fn leave(&mut self, input: &mut ChannelReadHalf) {
        let mut bytes = MOUSE_OFF.to_vec();
        self.graphics.free(&mut bytes);
        bytes.extend_from_slice(CONFIRM);
        self.unconfirmed += 1;
        if self.send(bytes).await.is_err() {
            return;
        }
        let _ = timeout(Duration::from_millis(500), async {
            while self.unconfirmed > 0 {
                let Some(msg) = input.wait().await else { break };
                if self.receive(msg).is_err() {
                    break;
                }
            }
        })
        .await;
        let _ = self.send(LEAVE.to_vec()).await;
    }
}
