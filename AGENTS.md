# Shingo

Native Signal client: Rust core (`core/`, calls in `calls/`) and a Qt/C++
UI on Telegram Desktop's `lib_ui` (`Shingo/`). README.md has the layout,
`docs/architecture.md` how each subsystem works and the Signal-Desktop
code it follows: read its part before changing one, and keep it current.
C++ paths below are under `Shingo/SourceFiles/`.

## Rules

- Never debug with a real account: not its data folder, database or
  logs. Run the app on a throwaway `XDG_DATA_HOME` with sample data
  (below), and reproduce there or find where Shingo differs from
  Signal-Desktop.
- Signal-Desktop is the reference for everything that talks to Signal's
  servers or keeps data (endpoints, headers, timeouts, retries, queues,
  storage): read its code first, mirror it and name the file you
  followed. Only the UI is Shingo's own. Clone Signal-Desktop, libsignal,
  RingRTC and tdesktop into `ref/` (gitignored) to read them.
- The storage service is read only: never write records or the
  manifest, it would change the account on every device.
- Never turn on a camera or screen sharing when testing calls.

## Build and test

- Everything builds in podman: `scripts/build.sh` (Debug, into
  `build/Debug`). Build dependencies go in `podman/Containerfile`, never
  on the host. `lib_ui` uses Qt's private headers, so the container's Qt
  must be exactly the host's.
- Development builds are Shingo Nightly (`core/flavor.h`, data in
  `shingo-nightly`); only `scripts/release.sh` builds Shingo, so the two
  never share an account.
- Rust tests, in the same container:
  `podman run --rm -v $PWD:$PWD -v shingo-cargo-registry:/opt/cargo/registry -v shingo-cargo-git:/opt/cargo/git -w $PWD/core localhost/shingo-build:latest cargo test --target-dir $PWD/build/Debug/cargo -p shingo-core`;
  the calls library likewise from `calls/`, with `--target-dir
  $PWD/build/Debug/calls-cargo`.
- `fake_server.rs` is a Signal server for tests, over libsignal's fake
  connection: people with devices who decrypt what we send. Tests of
  sending use it, as in `outbox.rs`.
- Sample data: `cargo run --example seed --features dev --
  <dir>/shingo-nightly` (same container), then run the app with
  `XDG_DATA_HOME=<dir> SHINGO_OFFLINE=1`. `--transfer` seeds a fresh link
  with a phone history to import instead, `--unlinked` a device that was
  unlinked; linking offline shows a code that links nothing.
- Screenshots: `QT_QPA_PLATFORM=offscreen SHINGO_SCREENSHOT=out.png
  SHINGO_SCREENSHOT_SIZE=1400x800`, with clicks, keys and other steps
  first in `SHINGO_SCREENSHOT_CLICK` (listed in `main.cpp`).
  `QT_FORCE_STDERR_LOGGING=1` shows Qt's warnings.
- Fakes, with `SHINGO_OFFLINE`: `SHINGO_FAKE_ONLINE=1` shows as
  connected, `SHINGO_FAKE_TYPING=chat:sender` starts typing,
  `SHINGO_FAKE_REACTION=chat:sender` reacts to our newest message there,
  `SHINGO_FAKE_BACKLOG=<messages>[:<people>]` replays a backlog to catch
  up on, `SHINGO_FAKE_CAPTCHA=1` asks for a captcha, which another start
  with `signalcaptcha://right` solves, `SHINGO_FAKE_MICROPHONE=1` records
  a tone, `SHINGO_FAKE_CALL_PEER` answers calls (`calls_fake_peer.h`).
  Run calls with `PULSE_SERVER=unix:/nonexistent
  PIPEWIRE_REMOTE=/nonexistent`.

## Things that bite

- libsignal's BoringSSL (in the core) and WebRTC's (in `calls/`) must
  never share a library, nor meet the system OpenSSL of Qt: hence two
  cdylibs. Keep RingRTC at Signal-Desktop's version (`package.json`) and
  the call `Signal` enum alike in `core/crates/shingo-core/src/calls.rs`
  and `calls/src/messages.rs`.
- The database is SQLCipher on the core's own crypto provider
  (`sqlcipher.rs`), never OpenSSL. Its key is in the Secret Service; in
  sample data `key.json` holds it.
- libsignal's store traits are `?Send`: protocol operations run in
  `spawn_blocking` + `block_on`, holding `Store::protocol_lock()`, never
  across network calls.
- Incoming envelopes are stored in batches in one transaction, so the
  store's own transactions are `savepoint()`s. Schema changes are a new
  `MIGRATIONS` entry in `store.rs`.
- UI ↔ core commands and events are CBOR maps with a `type`
  (`core/crates/shingo-core/src/lib.rs` ↔ C++ `core/core_service.cpp`):
  change both sides together. Catching up brings thousands of events:
  what's costly waits for `Service::eventsHandled()`.
- Local files are encrypted: the UI reads them through `Media::ReadFile`
  (`media/media_files.h`).
- `QAudioDecoder` stalls when asked to convert: decode in the file's own
  format. `Ui::ScrollArea::scrollHeight()` is the content's height, not
  the viewport's.
- Release AppImages build on AlmaLinux 9 with GCC 14
  (`podman/Containerfile.release`), which wants `operator==` on the types
  of a `std::variant` in an `rpl::variable`.

## Look

- Layers: the chat background lowest (`ChatBackground()`), `windowBg`
  cards on it; grouped sections on `boxDividerBg`. A surface differs from
  what it sits on by color, or as a card by its outline and shadow.
- The chat list and the chat's header are flush with the window's edges.
  What floats over the chat (bars, info panel, composer, panels) is a
  card: `historyComposeDockRadius` corners, `historyComposeShadow`,
  `Window::Theme::PaintCardOutline`.
- No title bar: the window's buttons sit in the header row
  (`window_title.h`, `setTitleControlsSkip`, `Window::MarkTitleArea`).

## C++ style

Follow tdesktop's conventions (its `AGENTS.md`): tabs, `auto`,
`u"..."_q`, rpl for events, no comments that restate code, sizes and
colors in `.style` files (colors from `lib_ui/ui/colors.palette`),
animation durations as `constexpr` in the `.cpp`. New sources and
`.style` files go in `Shingo/CMakeLists.txt`.
