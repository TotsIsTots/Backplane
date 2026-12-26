use super::*;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};

/// A line with one queue, as a link's socket is: `rate` bytes a second, `rtt` there and back. Counts what is under way.
struct Line { rate: f64, rtt: Duration, free: Mutex<Instant>, out: AtomicU64, most: AtomicU64, asks: AtomicUsize, most_asks: AtomicUsize, largest: AtomicU64, sent: AtomicU64 }
impl Line {
    fn new(mbit: f64, rtt_ms: u64) -> Arc<Line> {
        Arc::new(Line { rate: mbit * 125_000.0, rtt: Duration::from_millis(rtt_ms), free: Mutex::new(Instant::now()), out: 0.into(), most: 0.into(), asks: 0.into(), most_asks: 0.into(), largest: 0.into(), sent: 0.into() })
    }
    /// How long a key pressed now would take to its echo.
    fn key(&self) -> Duration { self.free.lock().unwrap().saturating_duration_since(Instant::now()) + self.rtt }
    async fn send(&self, n: u64) {
        self.most.fetch_max(self.out.fetch_add(n, SeqCst) + n, SeqCst);
        self.most_asks.fetch_max(self.asks.fetch_add(1, SeqCst) + 1, SeqCst);
        self.largest.fetch_max(n, SeqCst); self.sent.fetch_add(n, SeqCst);
        let end = { let mut f = self.free.lock().unwrap(); let e = (*f).max(Instant::now() + self.rtt / 2) + Duration::from_secs_f64(n as f64 / self.rate); *f = e; e };
        tokio::time::sleep_until(end + self.rtt / 2).await;
        self.out.fetch_sub(n, SeqCst); self.asks.fetch_sub(1, SeqCst);
    }
}
fn byte(i: u64) -> u8 { (i.wrapping_mul(2654435761) >> 13) as u8 }
fn bytes(at: u64, n: u64) -> Vec<u8> { (at..at + n).map(byte).collect() }
type Asked = std::pin::Pin<Box<dyn Future<Output = Ask> + Send>>;
type Pulling = Pull<Box<dyn Fn(u64, u64) -> Asked + Send + Sync>, fn() -> u64>;
fn pull(win: &Arc<Window>, line: &Arc<Line>, size: u64) -> Pulling {
    let l = line.clone();
    Pull::new(win.clone(), 0, size, "t".into(), || PIECE_MAX, Box::new(move |at, n| { let l = l.clone(); Box::pin(async move { l.send(n).await; Ask::Got { bytes: bytes(at, n), etag: "t".into() } }) }))
}
async fn whole(mut p: Pulling) -> Result<u64, String> { let mut at = 0; while let Some(b) = p.next().await { let b = b?; assert!(b == bytes(at, b.len() as u64), "in order"); at += b.len() as u64 } Ok(at) }
const MB: u64 = 1 << 20;

/// On main four pieces of 4 MB were queued at once: a key waited behind 16 MB (6.8 s at 20 Mbit/s) and no piece fitted the relay's 1 MB.
#[tokio::test(start_paused = true)]
async fn a_key_waits_a_fraction_of_a_second_behind_a_large_file_at_any_speed() {
    for (mbit, rtt) in [(2.0, 60), (5.0, 60), (20.0, 60), (20.0, 200), (100.0, 60), (100.0, 200)] {
        let (win, line) = (Arc::new(Window::default()), Line::new(mbit, rtt));
        win.heard(line.rtt);
        let t0 = Instant::now();
        let job = tokio::spawn(whole(pull(&win, &line, 20 * MB)));
        let mut keys = vec![];
        while !job.is_finished() { tokio::time::sleep(Duration::from_millis(100)).await; keys.push(line.key()) }
        assert_eq!(job.await.unwrap(), Ok(20 * MB));
        let took = t0.elapsed().as_secs_f64(); let ideal = 20.0 * MB as f64 / line.rate + line.rtt.as_secs_f64();
        keys.sort();
        let (mid, worst) = (keys[keys.len() / 2], *keys.last().unwrap());
        println!("{mbit} Mbit/s {rtt} ms: {took:.2} s (line {ideal:.2}), key median {mid:?} worst {worst:?}, at most {} bytes in {} asks", line.most.load(SeqCst), line.most_asks.load(SeqCst));
        assert!(mid < line.rtt + Duration::from_millis(700), "{mbit} Mbit/s: {mid:?}");
        assert!(took < ideal * 1.35 + 0.5, "{mbit} Mbit/s {rtt} ms: {took} against {ideal}");
        assert!(line.largest.load(SeqCst) <= PIECE_MAX && line.most_asks.load(SeqCst) <= ASKS);
    }
}

#[tokio::test(start_paused = true)]
async fn two_files_share_one_window() {
    let (win, line) = (Arc::new(Window::default()), Line::new(20.0, 60));
    win.heard(line.rtt);
    let (a, b) = tokio::join!(whole(pull(&win, &line, 6 * MB)), whole(pull(&win, &line, 6 * MB)));
    assert_eq!((a, b), (Ok(6 * MB), Ok(6 * MB)));
    assert!(line.most.load(SeqCst) <= 2 * MB, "{}", line.most.load(SeqCst));
    assert!(line.most_asks.load(SeqCst) <= ASKS);
    let s = win.st.lock().unwrap();
    assert_eq!((s.used, s.asks), (0, 0), "all room given back");
}

#[tokio::test(start_paused = true)]
async fn a_lost_piece_alone_is_asked_for_again_and_smaller() {
    let win = Arc::new(Window::default()); win.heard(Duration::from_millis(60));
    let log: Arc<Mutex<Vec<(u64, u64)>>> = Default::default(); let l = log.clone();
    let ask: Box<dyn Fn(u64, u64) -> Asked + Send + Sync> = Box::new(move |at, n| {
        let lost = { let mut g = l.lock().unwrap(); g.push((at, n)); at == 256 << 10 && n == 128 << 10 };
        let w = Duration::from_secs(if lost { 20 } else { 0 }) + Duration::from_millis(60);
        Box::pin(async move { tokio::time::sleep(w).await; if lost { Ask::Again } else { Ask::Got { bytes: bytes(at, n), etag: "t".into() } } })
    });
    let p: Pulling = Pull::new(win.clone(), 0, MB, "t".into(), || PIECE_MAX, ask);
    assert_eq!(whole(p).await, Ok(MB));
    let log = log.lock().unwrap();
    let again: Vec<_> = log.iter().filter(|(at, _)| (256 << 10..384 << 10).contains(at)).collect();
    assert_eq!(again, [&(256 << 10, 128 << 10), &(256 << 10, 64 << 10), &(320 << 10, 64 << 10)], "only the lost piece, in halves");
    assert_eq!(log.len(), 8 + 2, "nothing that had arrived was asked for again: {log:?}");
}

#[tokio::test(start_paused = true)]
async fn a_dead_link_ends_a_changed_file_ends_and_an_empty_one_is_nothing() {
    let run = |f: fn(u64, u64) -> Ask, wait: u64| async move {
        let win = Arc::new(Window::default()); let t = Instant::now();
        let ask: Box<dyn Fn(u64, u64) -> Asked + Send + Sync> = Box::new(move |at, n| Box::pin(async move { tokio::time::sleep(Duration::from_secs(wait)).await; f(at, n) }));
        let r = whole(Pull::new(win, 0, 5 * MB, "t".into(), || PIECE_MAX, ask)).await; (r, t.elapsed())
    };
    let (r, took) = run(|_, _| Ask::Again, 20).await;
    assert!(r.is_err() && took < Duration::from_secs(45), "{r:?} {took:?}");
    assert!(run(|at, n| Ask::Got { bytes: bytes(at, n), etag: if at < 2 * MB { "t" } else { "changed" }.into() }, 0).await.0.is_err());
    assert!(run(|at, n| Ask::Got { bytes: bytes(at, n / 2), etag: "t".into() }, 0).await.0.is_err(), "cut short there");
    assert!(run(|_, _| Ask::No("no such file".into()), 0).await.0 == Err("no such file".into()));
    let line = Line::new(20.0, 60);
    assert_eq!(whole(pull(&Arc::new(Window::default()), &line, 0)).await, Ok(0));
    assert_eq!(line.sent.load(SeqCst), 0);
    assert_eq!(whole(pull(&Arc::new(Window::default()), &line, PIECE_MIN)).await, Ok(PIECE_MIN));
}

#[tokio::test(start_paused = true)]
async fn a_slow_reader_holds_a_fixed_amount_and_one_that_stops_asks_for_no_more() {
    let (win, line) = (Arc::new(Window::default()), Line::new(1000.0, 5));
    let mut p = pull(&win, &line, 1 << 30);
    for _ in 0..20 { p.next().await.unwrap().unwrap(); tokio::time::sleep(Duration::from_secs(1)).await }
    assert!(line.sent.load(SeqCst) <= (20 + 1 + ASKS as u64) * PIECE_MAX, "{}", line.sent.load(SeqCst));
    drop(p);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let sent = line.sent.load(SeqCst);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(line.sent.load(SeqCst), sent);
    assert_eq!(win.st.lock().unwrap().used, 0);
}

/// The road under an open socket changed: 1 ms before, now 200 ms. The old quickest answer must not keep the window small for good.
#[tokio::test(start_paused = true)]
async fn a_road_that_became_longer_is_filled_again() {
    let (win, line) = (Arc::new(Window::default()), Line::new(100.0, 200));
    win.heard(Duration::from_millis(1));
    tokio::time::sleep(Duration::from_secs(5)).await;
    let t = Instant::now();
    assert_eq!(whole(pull(&win, &line, 600 * MB)).await, Ok(600 * MB));
    let (took, ideal) = (t.elapsed().as_secs_f64(), 600.0 * MB as f64 / line.rate);
    println!("longer road: {took:.1} s, line {ideal:.1}");
    assert!(took < ideal * 1.5, "{took} against {ideal}");
}

/// Minutes of one transfer: its own queue must not become the time answers are held against.
#[tokio::test(start_paused = true)]
async fn a_key_does_not_wait_longer_and_longer_behind_a_long_transfer() {
    let (win, line) = (Arc::new(Window::default()), Line::new(20.0, 60));
    win.heard(line.rtt);
    let t = Instant::now();
    let job = tokio::spawn(whole(pull(&win, &line, 1000 * MB)));
    let (mut early, mut late) = (vec![], vec![]);
    while !job.is_finished() {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if t.elapsed() < Duration::from_secs(60) { early.push(line.key()) } else if t.elapsed() > Duration::from_secs(300) { late.push(line.key()) }
    }
    early.sort(); late.sort();
    let (a, b, worst) = (early[early.len() / 2], late[late.len() / 2], *late.last().unwrap());
    let ideal = 1000.0 * MB as f64 / line.rate;
    println!("first minute {a:?}, after five {b:?}, worst {worst:?}; {:.0} s, line {ideal:.0}", t.elapsed().as_secs_f64());
    assert!(b < Duration::from_millis(900) && worst < Duration::from_millis(1800), "{b:?} {worst:?}");
    assert!(t.elapsed().as_secs_f64() < ideal * 1.1);
}

#[tokio::test(start_paused = true)]
async fn a_link_whose_files_were_quiet_starts_small_again() {
    let (win, line) = (Arc::new(Window::default()), Line::new(1000.0, 5));
    win.heard(line.rtt);
    whole(pull(&win, &line, 60 * MB)).await.unwrap();
    assert!(win.st.lock().unwrap().size > 4 * MB);
    tokio::time::sleep(QUIET + Duration::from_secs(1)).await;
    let p = win.take(MB, PIECE_MAX, true).await;
    assert_eq!((p.len, win.st.lock().unwrap().size), (PIECE_MAX, START));
}
