//! Per-operation progress and process-wide payload counters. Never keep rclone logs.
use std::{
    cell::RefCell,
    io::{self, BufRead, Read},
    process::{Command, Output, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
#[derive(Default, Clone)]
pub struct Stats {
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
    pub stop: bool,
    pub reused: u64,
}
pub type Meter = Arc<Mutex<Stats>>;
thread_local! {static CURRENT: RefCell<Option<Meter>>=const{RefCell::new(None)};}
pub fn enter(m: Option<Meter>) {
    CURRENT.set(m)
}
pub fn current() -> Option<Meter> {
    CURRENT.with_borrow(Clone::clone)
}
pub fn progress(phase: &'static str, done: u64, total: u64) {
    progress_with_reuse(phase, done, total, 0)
}
pub fn progress_with_reuse(phase: &'static str, done: u64, total: u64, reused: u64) {
    if let Some(m) = current() {
        let mut s = m.lock().unwrap();
        s.reused = reused;
        s.phase = phase;
        s.done = done;
        s.total = total
    }
}
static BYTES: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
pub fn totals() -> [u64; 2] {
    BYTES.each_ref().map(|a| a.load(Ordering::Relaxed))
}
fn record(m: &Option<Meter>, up: bool, n: u64) {
    BYTES[usize::from(!up)].fetch_add(n, Ordering::Relaxed);
    if let Some(m) = m {
        let mut s = m.lock().unwrap();
        if matches!(
            s.phase,
            "Uploading archive"
                | "Verifying archive"
                | "Downloading archive"
                | "Downloading engine"
        ) {
            s.done = s.done.saturating_add(n)
        }
    }
}
pub struct Download<R>(pub R);
impl<R: Read> Read for Download<R> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(b)?;
        record(&current(), false, n as u64);
        Ok(n)
    }
}
fn delta(line: &str, last: &mut u64) -> u64 {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
        return 0;
    };
    let stats = &value["stats"];
    let Some(n) = stats["bytes"].as_u64() else {
        return 0;
    };
    let n = n.saturating_sub(stats["serverSideCopyBytes"].as_u64().unwrap_or(0));
    let diff = n.saturating_sub(*last);
    *last = n;
    diff
}
pub fn output(cmd: &mut Command, args: &[&str]) -> io::Result<Output> {
    cmd.args(args);
    let up = match args.first().copied() {
        Some("copy" | "copyto") => !std::path::Path::new(args.last().unwrap()).is_absolute(),
        Some("check" | "cat") => false,
        _ => return cmd.output(),
    };
    let m = current();
    let mut p = cmd
        .args([
            "--stats",
            "500ms",
            "--stats-log-level",
            "NOTICE",
            "--use-json-log",
        ])
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let err = p.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut last = 0;
        for line in io::BufReader::new(err).lines().map_while(Result::ok) {
            let n = delta(&line, &mut last);
            if n > 0 {
                record(&m, up, n)
            }
        }
    });
    let out = p.wait_with_output();
    let _ = reader.join();
    out
}
#[test]
fn cumulative_stats_are_not_double_counted() {
    let mut last = 0;
    for (line, n) in [
        (r#"{"stats":{"bytes":100}}"#, 100),
        ("ignored", 0),
        (r#"{"stats":{"bytes":100}}"#, 0),
        (r#"{"stats":{"bytes":125}}"#, 25),
    ] {
        assert_eq!(delta(line, &mut last), n)
    }
}
