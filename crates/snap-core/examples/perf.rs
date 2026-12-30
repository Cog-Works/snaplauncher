//! Times and counts allocations on snap-core's hot paths, on made-up inputs:
//! `cargo run -p snap-core --example perf --profile dist -- [root|files|clip]`
use snap_core::{clipboard::History, engine::*, frecency::Frecency, model::*, storage};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

struct Counting;
static N: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicU64 = AtomicU64::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        N.fetch_add(1, Relaxed);
        BYTES.fetch_add(l.size() as u64, Relaxed);
        LIVE.fetch_add(l.size() as u64, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as u64, Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static A: Counting = Counting;

fn bench<T>(name: &str, iters: usize, mut f: impl FnMut() -> T) {
    black_box(f());
    let n0 = N.load(Relaxed);
    let b0 = BYTES.load(Relaxed);
    drop(black_box(f()));
    let (n, b) = (N.load(Relaxed) - n0, BYTES.load(Relaxed) - b0);
    let mut t: Vec<f64> = (0..iters)
        .map(|_| {
            let s = Instant::now();
            black_box(f());
            s.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    t.sort_by(f64::total_cmp);
    println!(
        "{name:<46} median {:>10.1} us  p95 {:>10.1} us  {n:>7} allocs {:>9} B",
        t[iters / 2],
        t[iters * 95 / 100],
        b
    );
}

struct Rng(u64);
impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}
const W: [&str; 40] = [
    "report",
    "invoice",
    "photo",
    "backup",
    "Project",
    "notes",
    "config",
    "Main",
    "index",
    "design",
    "summer",
    "travel",
    "test",
    "data",
    "render",
    "Budget",
    "final",
    "draft",
    "screenshot",
    "music",
    "video",
    "Lecture",
    "service",
    "controller",
    "model",
    "readme",
    "build",
    "release",
    "camera",
    "trip",
    "family",
    "resume",
    "contract",
    "tax",
    "order",
    "review",
    "meeting",
    "plan",
    "archive",
    "old",
];
const EXT: [&str; 10] = [
    "txt", "pdf", "jpg", "png", "rs", "java", "docx", "xlsx", "mp4", "json",
];

fn files(n: usize) -> Vec<PathBuf> {
    let mut r = Rng(0x9E3779B97F4A7C15);
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let depth = 1 + r.next(5);
        let mut dir = format!(
            r"C:\Users\Test\{}",
            [
                "Desktop",
                "Documents",
                "Downloads",
                "Pictures",
                "Music",
                "Videos"
            ][r.next(6)]
        );
        for _ in 0..depth {
            dir += &format!(r"\{}-{}", W[r.next(40)], r.next(50));
        }
        for _ in 0..(5 + r.next(40)) {
            if out.len() == n {
                break;
            }
            out.push(PathBuf::from(format!(
                r"{dir}\{}_{}_{}.{}",
                W[r.next(40)],
                W[r.next(40)],
                r.next(10000),
                EXT[r.next(10)]
            )));
        }
    }
    out
}
fn sources() -> Sources {
    let mut r = Rng(42);
    let apps = (0..250)
        .map(|i| {
            let name = format!("{} {} {i}", W[r.next(40)], W[r.next(40)]);
            App {
                target: format!(
                    r"shell:AppsFolder\{{6D809377-6AF0-444B-8957-A3773F02200E}}\{name}\{name}.exe"
                ),
                path: Some(format!(r"C:\Program Files\{name}\{name}.exe").into()),
                name,
            }
        })
        .collect();
    let mut s = Sources {
        apps,
        ..Default::default()
    };
    for i in 0..40 {
        let id = format!("app:{}", s.apps[i * 5].target);
        for _ in 0..i % 7 {
            s.frecency.record(&id, 1_000_000);
        }
    }
    s.windows = (0..20)
        .map(|i| OpenWindow {
            hwnd: i,
            title: format!("{} - {} - Google Chrome", W[r.next(40)], W[r.next(40)]),
            exe: r"C:\Program Files\Google\Chrome\Application\chrome.exe".into(),
        })
        .collect();
    s
}
fn main() {
    let only = std::env::args().nth(1).unwrap_or_default();
    let now = 1_000_100;
    if only.is_empty() || only == "root" {
        let mut e = Engine::new(sources());
        for q in [
            "",
            "c",
            "ch",
            "pro",
            "report",
            "visual studio",
            "zzzz",
            "12*7+3",
            "10 km to mi",
        ] {
            bench(&format!("root {q:?}"), 2000, || {
                e.search(View::Root, q, now)
            });
        }
        bench("rebuild 250 apps", 500, || e.rebuild());
    }
    if only.is_empty() || only == "files" {
        let l0 = LIVE.load(Relaxed);
        let f = files(200_000);
        println!(
            "200k paths live heap: {:.1} MB",
            (LIVE.load(Relaxed) - l0) as f64 / 1e6
        );
        let u = Frecency::default();
        let mut s = FileSearch::new(f);
        println!(
            "held by FileSearch: {:.1} MB",
            (LIVE.load(Relaxed) - l0) as f64 / 1e6
        );
        bench("build FileSearch from paths", 5, || {
            FileSearch::new(files(1000))
        });
        for q in [
            "r",
            "re",
            "report",
            "report_final",
            "tax pdf",
            "zqxj",
            "documents",
        ] {
            bench(&format!("files cold {q:?}"), 25, || {
                s.search("\u{1}", &u, now, || false);
                s.search(q, &u, now, || false)
            });
        }
        bench("files (reset query only)", 25, || {
            s.search("\u{1}", &u, now, || false)
        });
        bench("files typing r,re,rep,repo,repor,report", 15, || {
            s.search("\u{1}", &u, now, || false);
            for i in 1..=6 {
                black_box(s.search(&"report"[..i], &u, now, || false));
            }
        });
    }
    if only.is_empty() || only == "clip" {
        let mut h = History::default();
        let mut r = Rng(7);
        for i in 0..200 {
            let len = [30, 200, 2000, 20_000][r.next(4)];
            let mut t = format!("clip {i} ");
            while t.len() < len {
                t += W[r.next(40)];
                t.push(if r.next(9) == 0 { '\n' } else { ' ' });
            }
            if i % 10 == 0 {
                t += "é";
            }
            h.push(&t, i, 200);
        }
        let mut s = sources();
        s.history = h.clone();
        let e = Engine::new(s);
        for q in ["", "e", "re", "report 1", "invoice photo", "zqxj"] {
            bench(&format!("clipboard {q:?}"), 500, || {
                e.search(View::Clipboard, q, now)
            });
        }
        let path = std::env::temp_dir().join("snap-perf-clip.json");
        storage::save_snapshot(&path, &h).unwrap();
        println!(
            "clipboard.json {} KB",
            std::fs::metadata(&path).unwrap().len() / 1024
        );
        bench("load clipboard.json", 200, || {
            storage::load::<History>(&path).unwrap()
        });
        bench("copy: push new clip (snapshot held)", 500, || {
            let mut a = h.clone();
            a.push("new text here", 999, 200)
        });
        let _ = std::fs::remove_file(path);
    }
}
