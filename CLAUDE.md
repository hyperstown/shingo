# Shingo

Native Signal client: Rust core (`core/`) + Qt/C++ UI on Telegram Desktop's
`lib_ui` (`Shingo/`). See README.md for the layout.

## Build and test

- Everything builds in podman: `scripts/build.sh` (Debug). Don't install
  build dependencies on the host; add them to `podman/Containerfile`.
- Rust tests: `podman run --rm -v $PWD:$PWD -v shingo-cargo-registry:/opt/cargo/registry -v shingo-cargo-git:/opt/cargo/git -w $PWD/core localhost/shingo-build:latest cargo test --target-dir $PWD/build/Debug/cargo -p shingo-core`
- UI without a phone: seed sample chats (including a group, photos, a
  sticker and files) with
  `cargo run --example seed --features dev -- <dir>/Shingo` (same podman
  invocation), then run the app with `XDG_DATA_HOME=<dir> SHINGO_OFFLINE=1`.
  `-- <dir>/Shingo --transfer` instead links freshly with the phone's
  message history downloaded, which the app imports at startup;
  `--transfer-waiting` stays on the "Syncing messages" screen.
- Offscreen screenshots: `QT_QPA_PLATFORM=offscreen SHINGO_SCREENSHOT=out.png`,
  optionally `SHINGO_SCREENSHOT_CLICK="x,y;r:x,y;menu:Delete;key:Up"` to
  click, open a context menu, pick a menu item or press a key first
  (a single character like `key:a` also types it); `m:x,y` clicks inside
  the open menu, `d:x,y`, `v:x,y` and `u:x,y` press, move and release a
  held mouse button. `SHINGO_FAKE_MICROPHONE=1` records a tone instead
  of the microphone
  (window coordinates, the title bar is about 32px). UI settings live in
  `<data dir>/Shingo/settings.ini`.
- Reference sources for reading only live in `ref/` (gitignored):
  Signal-Desktop, libsignal, tdesktop. Signal-Desktop is the reference for
  protocol behavior; mirror it and name the file you followed.

## Things that bite

- The binary must be built against the host's exact Qt version (`lib_ui`
  uses Qt private headers). The image is Manjaro stable for that reason.
- The core is a cdylib on purpose: libsignal's BoringSSL would clash with
  the system OpenSSL used by Qt/lib_base if linked statically. Never link
  BoringSSL or anything using OpenSSL symbols into the C++ side.
- libsignal store traits are `?Send`. Protocol operations run inside
  `spawn_blocking` + `futures::executor::block_on`, holding
  `Store::protocol_lock()`; never hold that lock across network calls.
- UI ↔ core: commands and events are CBOR maps with a `type` field
  (`core/crates/shingo-core/src/lib.rs` ↔ `core/core_service.cpp`). Keep
  both sides in sync when changing either.
- Schema changes go in a new entry of `MIGRATIONS` in `store.rs`.
- The storage service is read only for us: never write records or the
  manifest, it would change the user's account on every device.
- Group messages fan out to each member as 1:1 messages (no sender keys
  yet); group state comes from the storage service host via
  `groups::fetch`, which needs zkgroup auth credentials.
- Avatars and attachments are files under the data directory
  (`avatars/`, `attachments/`), referenced from the database by relative
  path. The UI writes files to send into `tmp/`, which is cleared at
  startup.
- `Ui::ScrollArea::scrollHeight()` is the content height, not the
  viewport, so `Ui::SetStickyBottomScroll` doesn't work with it; the
  history widget keeps itself at the bottom.

## C++ style

Follow tdesktop conventions (`ref/tdesktop/AGENTS.md`): tabs, `auto`,
`u"..."_q`, rpl for events, no comments that restate code, all sizes and
colors in `.style` files (colors must be palette names from
`lib_ui/ui/colors.palette`), animation durations as `constexpr` in `.cpp`.
New sources and `.style` files must be added to `Shingo/CMakeLists.txt`.
