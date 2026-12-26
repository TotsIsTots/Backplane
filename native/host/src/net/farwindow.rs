//! How many bytes of files are asked for at once from one linked machine. Everything on a link shares one ordered socket: what a file has
//! under way there, a key, a list and a picture wait behind. So all files of a link share one window (`of`), and `Pull` fetches through it.
//!
//! Size: it starts at `START`. An answer that took under `FAST` more than the quickest recent answer of the link lets it grow by its bytes;
//! one that took over `SLOW` more halves it at once (once per window: only an answer asked for after the last cut counts), a lost one quarters it.
//! In between it stays, so what waits on the line is kept to a fraction of a second at any speed.
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::{oneshot, Notify};
use tokio::time::Instant;

const START: u64 = 1 << 20;
const MIN: u64 = 128 << 10;
/// Requests a link's files may have waiting, of the 32 the owner takes at once (`peerws::MAX_INFLIGHT_REQ`): the rest stays for everything else.
pub const ASKS: usize = 8;
const PIECE_MIN: u64 = 64 << 10;
/// The largest piece: with its header it fits one message of the relay bridge (1 MiB, guard/src/cloud/bridge.rs `MAX_WS_BRIDGE_BYTES`).
pub const PIECE_MAX: u64 = 960 << 10;
/// The largest piece as base64 in JSON: the relay bridge takes HTTP answers up to 512 KB.
pub const JSON_PIECE: u64 = 256 << 10;
const MAX: u64 = ASKS as u64 * PIECE_MAX;
const FAST: Duration = Duration::from_millis(200);
const SLOW: Duration = Duration::from_millis(600);
/// How long the quickest answer counts (two spans of it are kept): the road under an open socket can change. Each new span begins with a
/// quarter of the window, so that a long transfer's own queue does not become the time others are held against.
const SPAN: Duration = Duration::from_secs(15);
/// A link whose files were quiet this long starts at `START` again.
const QUIET: Duration = Duration::from_secs(30);
/// Tries for one piece, 1, 2, 4 and 8 s apart: a cut link is back within that.
const TRIES: u32 = 5;
/// A piece is not asked for again when nothing at all came from the link for this long.
const SILENT: Duration = Duration::from_secs(30);

struct State { size: u64, used: u64, asks: usize, cut: Option<Instant>, quick: [Option<Duration>; 2], span: Instant, heard: Instant, last: Instant }
pub struct Window { st: Mutex<State>, room: Notify, line: tokio::sync::Mutex<()> }

/// The window of `link`, one for as long as the hub runs.
pub fn of(home: &Path, link: &str) -> Arc<Window> {
    static W: LazyLock<Mutex<HashMap<(PathBuf, String), Arc<Window>>>> = LazyLock::new(Default::default);
    W.lock().unwrap().entry((home.to_path_buf(), link.to_string())).or_default().clone()
}

impl Default for Window {
    fn default() -> Window {
        let now = Instant::now();
        Window { st: Mutex::new(State { size: START, used: 0, asks: 0, cut: None, quick: [None; 2], span: now, heard: now, last: now }), room: Notify::new(), line: Default::default() }
    }
}
impl State {
    fn heard(&mut self, took: Duration) {
        let now = Instant::now();
        self.heard = now;
        if now - self.span > SPAN {
            self.quick = [None, self.quick[0]];
            self.span = now;
            if self.asks > 0 { self.size = (self.size / 4).max(MIN); self.cut = Some(now) }
        }
        self.quick[0] = Some(self.quick[0].map_or(took, |q| q.min(took)));
    }
    fn cut(&mut self, asked: Instant, by: u64) {
        if self.cut.is_some_and(|c| asked <= c) { return }
        self.size = (self.size / by).max(MIN);
        self.cut = Some(Instant::now());
    }
}
impl Window {
    /// The link has a new socket, perhaps over another road: what was quick on the old one says nothing.
    pub fn fresh(&self) { let mut s = self.st.lock().unwrap(); s.quick = [None; 2]; s.size = s.size.min(START) }
    /// An answer of any kind came over the link.
    pub fn heard(&self, took: Duration) { self.st.lock().unwrap().heard(took) }
    fn silent(&self) -> bool { self.st.lock().unwrap().heard.elapsed() > SILENT }
    fn piece(&self, cap: u64) -> u64 { (self.st.lock().unwrap().size / ASKS as u64).clamp(PIECE_MIN, PIECE_MAX).min(cap) }
    /// Room for one piece of at most `want` and `cap` bytes, in the order asked. `first`: a file whose size is not known yet asks for one piece
    /// alone, so on a quiet link that piece is the whole window.
    pub async fn take(self: &Arc<Self>, want: u64, cap: u64, first: bool) -> Permit {
        let _turn = self.line.lock().await;
        loop {
            {
                let mut s = self.st.lock().unwrap();
                if s.used == 0 && s.last.elapsed() > QUIET { s.size = s.size.min(START) }
                let size = if first && s.used == 0 { s.size } else { s.size / ASKS as u64 };
                let len = size.clamp(PIECE_MIN, PIECE_MAX).min(cap).min(want);
                if s.asks < ASKS && (s.used == 0 || s.used + len <= s.size) {
                    s.asks += 1;
                    s.used += len;
                    return Permit { full: s.used * 2 >= s.size, win: self.clone(), len, asked: Instant::now() }
                }
            }
            self.room.notified().await;
        }
    }
}

/// Bytes asked for and not here yet. Dropped, its room is free again.
pub struct Permit { win: Arc<Window>, pub len: u64, asked: Instant, full: bool }
impl Permit {
    /// `bytes` came for what was asked at `asked`.
    fn came(&self, bytes: u64) {
        let took = self.asked.elapsed();
        let mut s = self.win.st.lock().unwrap();
        let quick = s.quick.iter().flatten().min().copied().unwrap_or_default();
        s.heard(took);
        let more = took.saturating_sub(quick);
        if more > SLOW { s.cut(self.asked, 2) } else if more < FAST && self.full { s.size = (s.size + bytes).min(MAX) }
    }
    /// The first piece of a file came.
    pub fn done(self, bytes: u64) { self.came(bytes) }
    pub fn lost(&self) { self.win.st.lock().unwrap().cut(self.asked, 4) }
}
impl Drop for Permit {
    fn drop(&mut self) {
        { let mut s = self.win.st.lock().unwrap(); s.asks -= 1; s.used -= self.len; s.last = Instant::now(); }
        self.win.room.notify_one();
    }
}

/// What came of asking for one piece.
pub enum Ask { Got { bytes: Vec<u8>, etag: String }, /** no answer: worth another try */ Again, No(String) }

/// The bytes `at..to` of one file, in order. At most `ASKS` pieces are asked for or held here, so a slow reader costs a fixed amount of memory;
/// dropped, it asks for nothing more.
pub struct Pull<A, C> { win: Arc<Window>, cap: C, at: u64, to: u64, etag: String, ask: Arc<A>, waiting: VecDeque<oneshot::Receiver<Result<Vec<u8>, String>>> }
impl<A, F, C> Pull<A, C> where A: Fn(u64, u64) -> F + Send + Sync + 'static, F: Future<Output = Ask> + Send + 'static, C: Fn() -> u64 + Clone + Send + 'static {
    /// `ask(at, len)` asks for one piece; `cap()` is the largest one the road open now can carry; every piece must carry `etag`.
    pub fn new(win: Arc<Window>, at: u64, to: u64, etag: String, cap: C, ask: A) -> Self { Pull { win, cap, at, to, etag, ask: Arc::new(ask), waiting: VecDeque::new() } }
    pub async fn next(&mut self) -> Option<Result<Vec<u8>, String>> {
        loop {
            let left = self.to.saturating_sub(self.at);
            if left == 0 && self.waiting.is_empty() { return None }
            let more = left > 0 && self.waiting.len() < ASKS;
            let (win, cap) = (self.win.clone(), (self.cap)());
            tokio::select! {
                biased;
                p = win.take(left, cap, false), if more => {
                    let (tx, rx) = oneshot::channel();
                    let (at, len) = (self.at, p.len);
                    self.at += len;
                    self.waiting.push_back(rx);
                    tokio::spawn(fetch(p, at, self.etag.clone(), self.cap.clone(), self.ask.clone(), tx));
                }
                r = async { self.waiting.front_mut().unwrap().await }, if !self.waiting.is_empty() => {
                    self.waiting.pop_front();
                    return Some(r.unwrap_or_else(|_| Err("That machine did not answer.".into())))
                }
            }
        }
    }
}
/// One piece on a task of its own, so its time is the line's and not the reader's. After a lost answer only what is missing is asked for, smaller.
async fn fetch<A, F, C>(mut p: Permit, at: u64, etag: String, cap: C, ask: Arc<A>, tx: oneshot::Sender<Result<Vec<u8>, String>>)
where A: Fn(u64, u64) -> F, F: Future<Output = Ask>, C: Fn() -> u64 {
    let (mut out, mut tries, mut n) = (Vec::new(), 0, p.len);
    let r = loop {
        if out.len() as u64 == p.len { break Ok(out) }
        if tx.is_closed() { return }
        n = n.min(p.len - out.len() as u64);
        p.asked = Instant::now();
        match ask(at + out.len() as u64, n).await {
            Ask::Got { bytes, etag: tag } => {
                if (!etag.is_empty() && tag != etag) || bytes.len() as u64 != n { break Err("file changed during sync".into()) }
                p.came(n);
                if out.is_empty() { out = bytes } else { out.extend_from_slice(&bytes) }
            }
            Ask::No(e) => break Err(e),
            Ask::Again => {
                p.lost();
                tries += 1;
                if tries >= TRIES || p.win.silent() { break Err("That machine is away.".into()) }
                tokio::time::sleep(Duration::from_millis(500 << tries)).await;
                n = p.win.piece(cap());
            }
        }
    };
    drop(p);
    let _ = tx.send(r);
}

#[cfg(test)]
mod tests;
