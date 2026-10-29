//! Fills a data directory with sample chats:
//! `cargo run --example seed --features dev -- <data dir>`
//!
//! Or, with `--transfer`, links freshly with the phone sending a sample
//! history, which the app imports at startup; `--transfer-waiting` keeps
//! it waiting for the phone.

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: seed <data dir> [--transfer | --transfer-waiting]");
    let dir = std::path::Path::new(&dir);
    match args.next().as_deref() {
        None => shingo_core::dev::seed(dir),
        Some("--transfer") => shingo_core::dev::seed_transfer(dir, false),
        Some("--transfer-waiting") => shingo_core::dev::seed_transfer(dir, true),
        Some(other) => panic!("unknown option {other}"),
    }
    .expect("seeding");
}
