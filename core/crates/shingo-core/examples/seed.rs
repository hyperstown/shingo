//! Fills a data directory with sample chats:
//! `cargo run --example seed --features dev -- <data dir>`

fn main() {
    let dir = std::env::args().nth(1).expect("usage: seed <data dir>");
    shingo_core::dev::seed(std::path::Path::new(&dir)).expect("seeding");
}
