# Shingo

Native Signal client: Rust core (`core/`) + Qt/C++ UI on Telegram Desktop's
`lib_ui` (`Shingo/`). See README.md for the layout.

## Build and test

- Everything builds in podman: `scripts/build.sh` (Debug). Don't install
  build dependencies on the host; add them to `podman/Containerfile`.
- Builds are Shingo Nightly (`core/flavor.h`): data in
  `~/.local/share/shingo-nightly`, `shingo-nightly.desktop`, the name in
  titles and notifications. Only `scripts/release.sh` builds Shingo
  itself (`-DSHINGO_RELEASE=ON`), with `~/.local/share/Shingo`, so a
  release and a development build never share an account.
- Versions: the version is in `CMakeLists.txt`, `core/Cargo.toml`,
  `calls/Cargo.toml` and both `Cargo.lock`s; a release is a `Version
  X.Y.Z` commit built with `scripts/release.sh`. Nightly shows it with
  `-dev` after it, and the first change after a release bumps the patch
  version, so a development build never shows a released number.
- Rust tests: `podman run --rm -v $PWD:$PWD -v shingo-cargo-registry:/opt/cargo/registry -v shingo-cargo-git:/opt/cargo/git -w $PWD/core localhost/shingo-build:latest cargo test --target-dir $PWD/build/Debug/cargo -p shingo-core`;
  the calls library the same way with `-w $PWD/calls` and
  `--target-dir $PWD/build/Debug/calls-cargo` (its test places a real
  call between two endpoints in one process).
- UI without a phone: seed sample chats (including a group, photos, a
  sticker and files) with
  `cargo run --example seed --features dev -- <dir>/shingo-nightly` (same podman
  invocation), then run the app with `XDG_DATA_HOME=<dir> SHINGO_OFFLINE=1`.
  `-- <dir>/shingo-nightly --transfer` instead links freshly with the phone's
  message history downloaded, which the app imports at startup;
  `--transfer-waiting` stays on the "Syncing messages" screen.
- Offscreen screenshots: `QT_QPA_PLATFORM=offscreen SHINGO_SCREENSHOT=out.png`
  (`SHINGO_SCREENSHOT_SIZE=1400x800` sizes the window first),
  optionally `SHINGO_SCREENSHOT_CLICK="x,y;r:x,y;menu:Delete;key:Up"` to
  click, open a context menu, pick a menu item or press a key first
  (a single character like `key:a` also types it); `m:x,y` clicks inside
  the open menu, `d:x,y`, `v:x,y` and `u:x,y` press, move and release a
  held mouse button; `w:x,y` clicks inside another window, such as a
  chat or call window; `s:x,y,delta` turns the mouse wheel there (120
  a notch, positive scrolls up); `text:...` types into the focused field
  and `wait` waits a step (link previews fetch from the real website).
  Qt's own warnings go to the journal unless `QT_FORCE_STDERR_LOGGING=1`.
  `SHINGO_FAKE_TYPING=chat:sender,chat:sender` (with
  `SHINGO_OFFLINE`) has them start typing a second after startup.
  `SHINGO_FAKE_MICROPHONE=1` records a tone instead
  of the microphone. Calls without a phone: `SHINGO_FAKE_CALL_PEER=1`
  answers our calls with a moving test picture, `=ringing` never
  answers, `=incoming:<chat id>` (or `incoming-video:`) calls us;
  `=group` makes group calls join without a call server, with a few
  contacts in them (call links are made and joined without it too, with
  someone waiting to be let in), and `=group-ring:<group chat id>` rings
  that group. Run
  call tests with `PULSE_SERVER=unix:/nonexistent
  PIPEWIRE_REMOTE=/nonexistent` so nothing rings out loud or opens the
  microphone, and don't turn on the camera or screen sharing
  (window coordinates, the title bar is about 32px). UI settings live in
  `<data dir>/shingo-nightly/settings.ini`.
- Reference sources for reading only live in `ref/` (gitignored):
  Signal-Desktop, libsignal, tdesktop. Signal-Desktop is the reference for
  everything that talks to Signal's servers or keeps data (requests,
  endpoints, headers, timeouts, retries, queues, storage): read its code
  first, mirror it and name the file you followed. Only the UI is ours.
- Never debug with the user's real account: not its data folder, its
  database or its log lines in the journal. Reproduce with seeded data, or
  find where Shingo differs from Signal-Desktop.

## Things that bite

- The binary must be built against the host's exact Qt version (`lib_ui`
  uses Qt private headers). The image is Manjaro stable for that reason.
- Release AppImages build with `scripts/release.sh` in
  `podman/Containerfile.release`: AlmaLinux 9 (glibc 2.34), GCC 14 and
  Qt's official binaries, so the code must compile with GCC 14 too (it
  wants `operator==` on the types of a `std::variant` in an
  `rpl::variable`, which newer GCC doesn't). Restarting and the launcher
  entry go through `Core::Sandbox::ExecutablePath()`, the AppImage file
  when Shingo runs from one.
- The core is a cdylib on purpose: libsignal's BoringSSL would clash with
  the system OpenSSL used by Qt/lib_base if linked statically. Never link
  BoringSSL or anything using OpenSSL symbols into the C++ side.
- libsignal store traits are `?Send`. Protocol operations run inside
  `spawn_blocking` + `futures::executor::block_on`, holding
  `Store::protocol_lock()`; never hold that lock across network calls.
- Calls are a second cdylib, `calls/` (RingRTC on Signal's prebuilt
  WebRTC, downloaded into `build/webrtc`). WebRTC carries an unprefixed
  BoringSSL, so it must never share a library with libsignal. Keep the
  RingRTC tag at Signal-Desktop's (`package.json`). The call `Signal`
  enum exists in both `core/.../calls.rs` and `calls/src/messages.rs`;
  the UI passes it through, so keep them alike.
- Group calls: the calls library talks to Signal's call server itself
  (ureq on rustls, `calls/src/http.rs`); the core gives it the members
  and the token from /v2/groups/token. Group call messages
  (CallMessage.opaque) go like other group messages, with our sender
  key (`Outgoing::send_call_message_to_group`).
- Call links: the calls library makes and parses their keys
  (`shingo_calls_query`, answered at once) and talks to the call server;
  the core makes the zkgroup presentations, keeps them in `call_links`
  and syncs new ones with CallLinkUpdate. Their calls are group calls
  whose conversation id is `link:<room id in hex>`.
- UI ↔ core: commands and events are CBOR maps with a `type` field
  (`core/crates/shingo-core/src/lib.rs` ↔ `core/core_service.cpp`). Keep
  both sides in sync when changing either.
- Schema changes go in a new entry of `MIGRATIONS` in `store.rs`.
- Incoming envelopes that arrive together (up to 30, like Signal-Desktop's
  decryptAndCacheBatch) are processed in one transaction
  (`Receiver::process_batch`, `Store::in_transaction`) holding the
  protocol lock, and acked once it's committed: one sync to disk per
  batch instead of several per message. The store's own transactions
  must therefore be `connection.savepoint()`, never `transaction()`,
  which fails inside one.
- The database is SQLCipher, whose crypto comes from the core's own
  provider (`sqlcipher.rs`, selected by `LIBSQLITE3_FLAGS` in
  `core/.cargo/config.toml`, which also hands libsqlite3-sys an empty
  libcrypto): it must never link OpenSSL. Its key is in the Secret
  Service (`database_key.rs`), the entry named by `key.json` next to the
  database; with `SHINGO_OFFLINE` and in seeded data `key.json` holds
  the key itself. A plain database from before is encrypted in place
  at startup. To look inside one: `sqlcipher shingo.db` and
  `PRAGMA key = "x'<key in hex>'";`.
- The storage service is read only for us: never write records or the
  manifest, it would change the user's account on every device.
- Message requests: whether a chat is accepted is `accepted_sql` in
  `messages.rs` (Signal-Desktop's `isConversationAccepted`; calls use
  `trusted_sql`). Until then the chat shows Block / Delete / Accept
  instead of a composer, and we send no read receipts or typing there.
- Messages to others go sealed (`sealed_sender.rs`): over an
  unauthenticated connection `Outgoing` keeps, with our sender
  certificate and the recipient's access key from their profile key.
  The server turning one down marks them `sealed_sender` disabled and
  the message goes again unsealed; messages to our own devices are never
  sealed.
- Group messages (`Outgoing::send_to_group`, Signal-Desktop's
  `sendToGroup.preload.ts`) go with our sender key in one sealed
  multi-recipient message to members with group send endorsements
  (`group_send.rs`, kept from each group fetch and fetched again when
  they run out), after a SenderKeyDistributionMessage to devices that
  lack it (`sender_key_devices`); everyone else, or everyone when that
  fails, gets 1:1 messages, sealed with the member's endorsement when
  there's no access key. Data messages are kept two weeks in `send_log`
  (`send_log.rs`, Signal-Desktop's sendLog) and marked resendable: a
  retry request (DecryptionErrorMessage) makes the device get our
  sender key again and `Shared::answer_retry_requests` send the
  message to that person again. Group state comes from the storage service host via
  `groups::fetch`, which needs zkgroup auth credentials. Our changes go
  through `Shared::change_group` (Signal-Desktop's `modifyGroupV2`):
  fetch, build `GroupChange.Actions` from the `groups::*_change`
  builders, PATCH it (again on 409), show the signed change as a notice,
  fetch again, then send it to the members as a group update with the
  change in its `GroupContextV2`. Who is invited or asks to join is in
  `group_pending`, our role per group in `Conversation.group`.
- Voice messages, audio and video play through Qt Multimedia's FFmpeg
  backend from the decrypted file in memory: one app-wide
  `Media::AudioPlayer` (`media/media_player.h`, on `Data::Session`) and
  the viewer for video. What the sender's app didn't send (an audio
  file's waveform and length, a video's length, size and first frame)
  `Media::Prober` (`media/media_probe.h`) measures once and the core
  keeps (`attachments.waveform`, `duration`, `thumbnail`).
  `QAudioDecoder` stalls when asked to convert, so it decodes in the
  file's own format. The seeded chat with Bob has voice messages, an
  audio file and a short YUV4MPEG2 video, which FFmpeg plays without a
  codec. A played voice message is `messages.viewed`, sent on as
  Signal's viewed receipt and sync.
- Pins and group admins' deletes are in `pins.rs` (Signal-Desktop's
  `PinnedMessages.preload.ts` and `canDeleteForEveryone.preload.ts`):
  `pinned_messages` rows that the expiry loop drops when they run out,
  a `GroupUpdate::Pinned` notice whose `Message.notice_target` the UI
  jumps to, and `messages.deleted_by` for the admin who deleted a
  message. The UI asks for a chat's pins with `load_pinned_messages`
  and gets `pinned_messages` again whenever they change.
- Polls (`polls.rs`) are messages whose body is the question, with a
  `polls` row and one `poll_votes` row per voter holding their latest
  vote (Signal-Desktop's voteCount decides which is latest). Votes and
  endings change the poll message; ending also leaves a notice
  (`GroupUpdate::PollEnded`, also in 1:1 chats).
- Attachments at a negative position aren't files of the message: -1
  is a link preview's picture, -2 a long text (`text/x-signal-plain`,
  `long_text.rs`), whose download becomes the body, -3 a shared
  contact's photo. Shared contacts (`shared_contacts.rs`) are messages
  whose body is the name, with the card as JSON in `shared_contacts`;
  "Message" follows Signal-Desktop's `resolveSharedContact`, and the
  chat with a contact's ACI is made only when it's clicked. View-once
  messages (`view_once.rs`) are `messages.view_once` with their one
  attachment until opened, then `viewed` without it; the UI reads the
  file before telling the core, which erases it. What Shingo can't show
  yet (payments, donations...) is stored as a message whose body says
  what came, flagged `unsupported` (`unsupported.rs`), so nothing
  arrives without a trace.
- Others' profiles are fetched like Signal-Desktop's `doGetProfile`
  (`Shared::fetch_profile`): sealed with their access key, versioned;
  refused, sealed sender to them stops and the last key their profile
  decrypted with (`last_profile_key`) or none asks signed in. A profile
  that isn't found or a name that doesn't decrypt never clears the name
  we had; the identity key a profile carries is kept.
- Attachments download like Signal-Desktop's AttachmentDownloadManager:
  six at a time, the one queued last first (`Store::claim_next_download`),
  so a new message's photo or one the user clicked never waits behind a
  transferred history's backlog; into `downloads/<id>` so a later try
  resumes; 404 (403 on CDN 0) is final, other failures try again after
  30 s, 5 min, 50 min and 6 h, then fail, and show as clickable while
  they wait. Ones older than `attachments::TRANSIT_MAX_AGE` can't be on
  Signal's servers and aren't queued (taken out at startup and after a
  transfer).
- `https.rs` follows Desktop's `_outerAjax`: a 30 s timeout, requests
  that got no answer tried three times a second apart, and a storage
  service 403 trusted only with `x-signal-timestamp` on it.
- Avatars and attachments are files under the data directory
  (`avatars/`, `attachments/`), referenced from the database by relative
  path and encrypted under a key derived from the database key
  (`local_files.rs`); the UI reads them only through `Media::ReadFile`
  and opens them through decrypted copies (`media/media_files.h`). The
  UI writes files to send into `tmp/`, which is cleared at startup and
  isn't encrypted.
- `Ui::ScrollArea::scrollHeight()` is the content height, not the
  viewport, so `Ui::SetStickyBottomScroll` doesn't work with it; the
  history widget keeps itself at the bottom.

## Look

Light and Dark are layered the same way: the chat background is the
lowest layer (Light `#e6e6e6`, Dark `#121212`, in `ChatBackground()`),
and what sits on it is `windowBg` (white, `#191919`). The chat list and
the chat's header are flush with the window's edges, the header going
from the list to the right edge over the info's column too; each casts
the cards' shadow on the chat (`Window::Theme::CreateEdgeShadow`).
What floats over the chat (the bars under the header, the info panel
under it, the composer, voice bar, mentions, emoji panel) is a card:
`historyComposeDockRadius` corners, a soft shadow (`historyComposeShadow`)
and `Window::Theme::PaintCardOutline`, with its contents inset by
`lineWidth` so the outline shows. Where the info covers the chat it
takes the chat's place, flush header and all, left by a back arrow.
Messages and solid notices have a 1px shadow under them
(`msgInShadow`). Grouped sections sit on `boxDividerBg`, the chat
background's color in both (white cards on a lighter gray barely
showed). Never make a surface the same color as what it
sits on. There's no title bar (`Window::CardTitle`, `window_title.h`):
the window's buttons sit in the header row at their side, on the side
the desktop puts them, and the headers leave room for them
(`setTitleControlsSkip`). The window moves by widgets marked with
`Window::MarkTitleArea`.

## C++ style

Follow tdesktop conventions (`ref/tdesktop/AGENTS.md`): tabs, `auto`,
`u"..."_q`, rpl for events, no comments that restate code, all sizes and
colors in `.style` files (colors must be palette names from
`lib_ui/ui/colors.palette`), animation durations as `constexpr` in `.cpp`.
New sources and `.style` files must be added to `Shingo/CMakeLists.txt`.
