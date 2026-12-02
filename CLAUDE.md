# Shingo

Native Signal client: Rust core (`core/`) + Qt/C++ UI on Telegram Desktop's
`lib_ui` (`Shingo/`). README.md has the layout; how each subsystem works,
and the Signal-Desktop code it follows, is in `docs/architecture.md`: read
its part before changing one, and keep it current.

## Rules

- Never debug with the user's real account: not its data folder, its
  database or its log lines in the journal. Reproduce with seeded data, or
  find where Shingo differs from Signal-Desktop.
- Signal-Desktop is the reference for everything that talks to Signal's
  servers or keeps data (requests, endpoints, headers, timeouts, retries,
  queues, storage): read its code first, mirror it and name the file you
  followed. Only the UI is ours. It's in `ref/` (gitignored, read only)
  with libsignal and tdesktop.
- The storage service is read only for us: never write records or the
  manifest, it would change the user's account on every device.

## Build and test

- Everything builds in podman: `scripts/build.sh` (Debug). Build
  dependencies go in `podman/Containerfile`, never on the host.
- Builds are Shingo Nightly (`core/flavor.h`, data in
  `~/.local/share/shingo-nightly`). Only `scripts/release.sh`
  (`-DSHINGO_RELEASE=ON`) builds Shingo, with `~/.local/share/Shingo`, so
  the two never share an account.
- The version is in `CMakeLists.txt`, `core/Cargo.toml`,
  `calls/Cargo.toml` and both `Cargo.lock`s. A release is a `Version
  X.Y.Z` commit built with `scripts/release.sh`; the first change after it
  bumps the patch version. Nightly shows it with `-dev` after it.
- Rust tests:
  `podman run --rm -v $PWD:$PWD -v shingo-cargo-registry:/opt/cargo/registry -v shingo-cargo-git:/opt/cargo/git -w $PWD/core localhost/shingo-build:latest cargo test --target-dir $PWD/build/Debug/cargo -p shingo-core`;
  the calls library likewise with `-w $PWD/calls --target-dir
  $PWD/build/Debug/calls-cargo` (it places a real call in one process).
- Sample data: `cargo run --example seed --features dev --
  <dir>/shingo-nightly` (same podman invocation) seeds chats with a group,
  photos, a sticker, files, voice and video; run the app with
  `XDG_DATA_HOME=<dir> SHINGO_OFFLINE=1`. `--transfer` instead links
  freshly with a phone history the app imports at startup,
  `--transfer-waiting` stays on "Syncing messages". UI settings are in
  `<dir>/shingo-nightly/settings.ini`.
- Screenshots: `QT_QPA_PLATFORM=offscreen SHINGO_SCREENSHOT=out.png
  SHINGO_SCREENSHOT_SIZE=1400x800`, with steps first in
  `SHINGO_SCREENSHOT_CLICK`, separated by `;`: `x,y` click, `r:x,y`
  context menu, `menu:Delete` pick its item, `m:x,y` click in the menu,
  `key:Up` (`key:a` types it), `text:...` type, `d:`/`v:`/`u:x,y` press,
  move and release, `w:x,y` click in another window, `s:x,y,delta` wheel
  (120 a notch, positive is up), `wait` a step, `copy:path` /
  `copy-image:path` a file or a picture to the clipboard for
  `key:Ctrl+V`. Qt's warnings go to the
  journal unless `QT_FORCE_STDERR_LOGGING=1`.
- Fakes: `SHINGO_FAKE_TYPING=chat:sender,...` (with `SHINGO_OFFLINE`)
  starts typing a second in; `SHINGO_FAKE_ONLINE=1` (with
  `SHINGO_OFFLINE`) shows as connected, for screenshots;
  `SHINGO_FAKE_BACKLOG=<messages>[:<people>]` (with `SHINGO_OFFLINE`,
  seeded data only) catches up on that many messages from that many new
  people (40), timed in the log; `SHINGO_FAKE_MICROPHONE=1` records a tone;
  `SHINGO_FAKE_CALL_PEER=1` answers our calls with a test picture,
  `=ringing` never answers, `=incoming:<chat>` (or `incoming-video:`)
  calls us, `=group` runs group calls and call links without a call
  server (a few contacts in, someone waiting to be let in),
  `=group-ring:<group>` rings that group. Run calls with
  `PULSE_SERVER=unix:/nonexistent PIPEWIRE_REMOTE=/nonexistent`, and
  never turn on the camera or screen sharing.

## Things that bite

- The binary must be built against the host's exact Qt version (`lib_ui`
  uses Qt private headers); the build image is Manjaro stable for that.
- Release AppImages build in `podman/Containerfile.release`: AlmaLinux 9
  (glibc 2.34), GCC 14 and Qt's official binaries. GCC 14 wants
  `operator==` on the types of a `std::variant` in an `rpl::variable`.
  Restarting and the launcher entry go through
  `Core::Sandbox::ExecutablePath()`, the AppImage file when there is one.
- The core is a cdylib so that libsignal's BoringSSL never meets the
  system OpenSSL of Qt/lib_base: never link BoringSSL or anything using
  OpenSSL symbols into the C++ side. Calls are a second cdylib, `calls/`
  (RingRTC on Signal's prebuilt WebRTC in `build/webrtc`), because
  WebRTC's unprefixed BoringSSL must never share a library with
  libsignal. Keep the RingRTC tag at Signal-Desktop's (`package.json`),
  and the call `Signal` enum alike in `core/.../calls.rs` and
  `calls/src/messages.rs`.
- The database is SQLCipher with the core's own crypto provider
  (`sqlcipher.rs`, via `LIBSQLITE3_FLAGS` in `core/.cargo/config.toml`):
  it must never link OpenSSL. Its key is in the Secret Service
  (`database_key.rs`, entry named by `key.json`); offline and in seeded
  data `key.json` holds the key itself. To look inside:
  `sqlcipher shingo.db`, `PRAGMA key = "x'<key in hex>'";`.
- libsignal store traits are `?Send`: protocol operations run in
  `spawn_blocking` + `futures::executor::block_on`, holding
  `Store::protocol_lock()`, never across network calls.
- Incoming envelopes are stored in batches inside one transaction, so the
  store's own transactions must be `connection.savepoint()`, never
  `transaction()`, which fails inside one.
- Schema changes go in a new entry of `MIGRATIONS` in `store.rs`.
- UI ↔ core commands and events are CBOR maps with a `type` field
  (`core/crates/shingo-core/src/lib.rs` ↔ `core/core_service.cpp`):
  change both sides together.
- Local files are encrypted: the UI reads them only through
  `Media::ReadFile` and opens them through decrypted copies
  (`media/media_files.h`). Files to send go to `tmp/`, unencrypted and
  cleared at startup.
- `QAudioDecoder` stalls when asked to convert: decode in the file's own
  format.
- `Ui::ScrollArea::scrollHeight()` is the content height, not the
  viewport, so `Ui::SetStickyBottomScroll` doesn't work with it; the
  history widget keeps itself at the bottom.

## Look

- Light and Dark are layered alike: the chat background lowest (Light
  `#e6e6e6`, Dark `#121212`, `ChatBackground()`), `windowBg` on it
  (white, `#191919`). Grouped sections sit on `boxDividerBg`, the chat
  background's color, under `windowBg` cards. A surface differs from what
  it sits on by color, or as a card by its outline and shadow.
- The chat list and the chat's header are flush with the window's edges,
  the header running from the list to the right edge, each casting the
  cards' shadow on the chat (`Window::Theme::CreateEdgeShadow`).
- What floats over the chat (bars under the header, the info panel, the
  composer, voice bar, mentions, emoji panel) is a card:
  `historyComposeDockRadius` corners, `historyComposeShadow`,
  `Window::Theme::PaintCardOutline`, contents inset by `lineWidth`. Where
  the info covers the chat it takes its place, flush header and a back
  arrow. Messages and solid notices have a 1px shadow (`msgInShadow`).
- No title bar (`Window::CardTitle`, `window_title.h`): the window's
  buttons sit in the header row on the side the desktop puts them, headers
  leave room for them (`setTitleControlsSkip`), and the window moves by
  widgets marked with `Window::MarkTitleArea`.

## C++ style

Follow tdesktop conventions (`ref/tdesktop/AGENTS.md`): tabs, `auto`,
`u"..."_q`, rpl for events, no comments that restate code, all sizes and
colors in `.style` files (colors must be palette names from
`lib_ui/ui/colors.palette`), animation durations as `constexpr` in `.cpp`.
New sources and `.style` files must be added to `Shingo/CMakeLists.txt`.
