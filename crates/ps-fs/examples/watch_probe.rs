//! Diagnostic example: watch a path (arg 1) for 20s, print normalized
//! event paths as notify delivers them. Used to compare relative-vs-
//! absolute root behavior on real filesystems (_tmp diagnostic only).

use notify::Watcher as _;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

fn main() {
    let path = std::env::args().nth(1).expect("usage: watch_probe <path>");
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |event| {
        let _ = tx.send(event);
    })
    .expect("watcher");
    watcher
        .watch(Path::new(&path), notify::RecursiveMode::Recursive)
        .expect("watch");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        for event in rx.try_iter() {
            println!("{event:?}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
