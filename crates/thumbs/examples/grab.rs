//! Dev tool: `cargo run -p mp-thumbs --example grab -- <url> <out-dir> [t...]`
//! Opens a stream with the thumbnailer and writes the frames it makes.
use mp_thumbs::{ThumbEvent, Thumbnailer};
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let url = args.next().expect("url");
    let out = std::path::PathBuf::from(args.next().expect("out dir"));
    let times: Vec<f64> = args.filter_map(|a| a.parse().ok()).collect();
    std::fs::create_dir_all(&out).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let t = Thumbnailer::spawn(out.join("cache"), move |e| {
        let _ = tx.send(e);
    });
    t.open(&url, &url, Vec::new());
    let started = Instant::now();
    for want in &times {
        t.want(*want);
        let asked = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_secs(30)) {
                Ok(ThumbEvent::Ready { grid, .. }) => {
                    println!("ready after {:?}: {grid:?}", started.elapsed())
                }
                Ok(ThumbEvent::Frame(f)) => {
                    let path = out.join(format!("slot-{}.png", f.slot));
                    image::save_buffer(
                        &path,
                        &f.rgba,
                        f.width,
                        f.height,
                        image::ExtendedColorType::Rgba8,
                    )
                    .unwrap();
                    println!(
                        "t={want} slot {} {}x{} in {:?}",
                        f.slot,
                        f.width,
                        f.height,
                        asked.elapsed()
                    );
                    if f.slot == f.grid.slot(*want) {
                        break;
                    }
                }
                Ok(ThumbEvent::Unavailable { .. }) => {
                    println!("unavailable");
                    return;
                }
                Err(_) => {
                    println!("timeout");
                    return;
                }
            }
        }
    }
}
