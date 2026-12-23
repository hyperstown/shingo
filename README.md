<p align="center">
  <img src="Shingo/Resources/art/shingo.svg" width="128" height="128" alt="Shingo">
</p>

<h1 align="center">Shingo</h1>

<p align="center">
  <b>A native Signal client for Linux, built on Telegram Desktop's UI toolkit instead of Electron.</b><br>
  Signal's own libraries underneath, Telegram's look and speed on top.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Linux%20x86__64-informational" alt="Linux x86_64">
  <img src="https://img.shields.io/badge/Qt-6.11-41CD52?logo=qt&logoColor=white" alt="Qt 6.11">
  <img src="https://img.shields.io/badge/Rust-1.93%2B-000000?logo=rust" alt="Rust 1.93+">
  <img src="https://img.shields.io/badge/C%2B%2B-20-00599C?logo=cplusplus" alt="C++20">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="License: AGPL-3.0"></a>
</p>

<p align="center">
  <img src="docs/screenshots/chat.png" width="900" alt="A group chat in Shingo with a photo, polls and a pinned message">
</p>

Shingo (信号, *shingō*, Japanese for "signal") is a desktop client for
[Signal](https://signal.org). The part that talks to Signal is a Rust core
on Signal's own [libsignal](https://github.com/signalapp/libsignal) and
[RingRTC](https://github.com/signalapp/ringrtc), written to do what
[Signal Desktop](https://github.com/signalapp/Signal-Desktop) does, down
to its requests, retries and storage. The interface is Qt, made with
[Telegram Desktop](https://github.com/telegramdesktop/tdesktop)'s UI
libraries, so it starts fast, stays light and feels like Telegram.

It links to your phone as a secondary device, like Signal Desktop, and
can bring your message history along. Messages and files are stored
encrypted, with the key in your system keyring.

> [!NOTE]
> Shingo is an unofficial client. It is not made, endorsed or supported
> by Signal Messenger LLC, so please don't ask Signal's support about it.
> It is young: expect rough edges.

## Features

- **Linking and history transfer**: scan a QR code with your phone, and
  bring your chats, reactions, edits and recent attachments over.
- **Chats and groups**: 1:1 and group messaging with sealed sender and
  sender keys; create and edit groups, manage members, admins,
  permissions and group links; message requests.
- **Photos, videos and files**: albums, a viewer with video playback,
  GIFs and stickers; a send box with a caption, high quality and
  view-once, and a photo editor to crop, rotate, draw and add text.
- **Voice messages**: hold to record or lock it hands free, play with the
  waveform at 0.5× to 2×, the next one playing after.
- **Voice and video calls**: 1:1 and group calls through RingRTC, screen
  sharing, call links and a call history synced with your phone.
- **Everything a message can be**: formatting and spoilers, mentions,
  replies, forwards, reactions, edits with their history, deleting for
  everyone, polls, pinned messages, shared contacts and link previews.
- **Privacy**: disappearing messages, view-once media, safety numbers and
  verification, blocking and spam reports, and calls with strangers
  relayed so they don't learn your IP address.
- **In sync with your phone**: read state, contacts and their names,
  archived, pinned and muted chats, blocks and call history.
- **Search**: chats, contacts and messages, or within one chat.
- **Notifications**: desktop notifications (inline replies on KDE
  Plasma), the unread count on the taskbar, an optional tray icon and a
  cooldown for busy chats.
- **Themes**: Light and Dark in Signal's colors, Dawn and Dusk, and
  Telegram's classic themes; chat wallpapers and colors; follows the
  desktop's dark mode.
- **Telegram Desktop's comforts**: its emoji panel, spell checking, chat
  export to HTML or JSON, chats in windows of their own and interface
  scaling.

## Screenshots

<table>
  <tr>
    <td align="center"><img src="docs/screenshots/dusk.png" alt="A chat with a photo album in the Dusk theme"><br><sub>The Dusk theme</sub></td>
    <td align="center"><img src="docs/screenshots/chat-info-dark.png" alt="A group's info in the Dark theme"><br><sub>A group's info, Dark theme</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="docs/screenshots/send-photo.png" alt="The box for sending a photo, with its caption, quality and view-once"><br><sub>Sending a photo</sub></td>
    <td align="center"><img src="docs/screenshots/photo-editor.png" alt="The photo editor with a highlighted text on a picture"><br><sub>The photo editor</sub></td>
  </tr>
  <tr>
    <td align="center" colspan="2"><img src="docs/screenshots/group-call.png" width="480" alt="A group call with four participants"><br><sub>A group call</sub></td>
  </tr>
</table>

## Installation

### AppImage

Download `Shingo-<version>-x86_64.AppImage` from the
[latest release](https://github.com/hyperstown/shingo/releases/latest),
then:

```sh
chmod +x Shingo-*-x86_64.AppImage
./Shingo-*-x86_64.AppImage
```

On Signal on your phone, open Settings → Linked devices → Link a new
device and scan the code Shingo shows. Shingo then adds itself to your
application launcher.

The AppImage carries its own Qt and runs on distributions with glibc
2.34 or newer: Ubuntu 22.04, Debian 12, Fedora, Arch, openSUSE
Tumbleweed and the like. Like any AppImage it mounts itself with FUSE
(`fusermount` or `fusermount3`); without FUSE, start it with
`--appimage-extract-and-run`.

There are no distribution packages yet.

### From source

See [Building](#building).

## Requirements

- **Linux on x86_64**, X11 or Wayland.
- **Signal on a phone.** Shingo links to an existing account as a
  secondary device, like Signal Desktop; it can't register one.
- **A Secret Service keyring**: KWallet, GNOME Keyring or another. It
  keeps the key to Shingo's database. Without one, the key is in a file
  next to the database, where it protects little.
- **PulseAudio or PipeWire** for sound and calls. On Wayland, screen
  sharing asks through the desktop portal which screen or window to share.

## Building

Everything builds in a podman container, so the host needs only podman
and the Qt the app runs with. Telegram's `lib_ui` uses Qt's private
headers, so the container is Manjaro stable and must have exactly the
host's `qt6-base`; the build script checks this.

```sh
git submodule update --init --recursive
scripts/build.sh            # Debug build into build/Debug
scripts/build.sh Release    # Release build into build/Release
scripts/build.sh shell      # a shell inside the build container
scripts/build.sh image      # rebuild the container image
```

The first build compiles libsignal and BoringSSL and takes several
minutes. Calls use RingRTC, whose build downloads Signal's prebuilt WebRTC
(checked against its checksum) into `build/webrtc`.

Run it with `build/Debug/shingo`. What you build yourself is **Shingo
Nightly**, with its own data folder, so you can try a build without
touching the account you use day to day. To put it in your application
launcher:

```sh
scripts/build.sh Release
scripts/install.sh Release      # into ~/.local; PREFIX=... for elsewhere
scripts/install.sh uninstall
```

### Release AppImage

The builds above run only with the host's own Qt. `scripts/release.sh`
builds the AppImage, which carries its own, in a container of its own:
AlmaLinux 9 for an old enough glibc, GCC 14, and Qt's official binaries
of the same Qt version as the host's.

```sh
scripts/release.sh          # build/AppImage/Shingo-<version>-x86_64.AppImage
scripts/release.sh shell    # a shell inside the release container
scripts/release.sh image    # rebuild the release image
```

## Trying it without an account

After a build, the core can seed a data folder with sample chats: a
group, photos, a sticker, files, voice messages and video. Run the app on
it offline:

```sh
mkdir -p /tmp/shingo
podman run --rm -v $PWD:$PWD -v /tmp/shingo:/tmp/shingo \
  -v shingo-cargo-registry:/opt/cargo/registry \
  -v shingo-cargo-git:/opt/cargo/git -w $PWD/core \
  localhost/shingo-build:latest \
  cargo run --target-dir $PWD/build/Debug/cargo --example seed --features dev \
  -- /tmp/shingo/shingo-nightly
XDG_DATA_HOME=/tmp/shingo SHINGO_OFFLINE=1 build/Debug/shingo
```

## Where things live

| What | Where |
|---|---|
| Messages, files and settings | `~/.local/share/Shingo` (`~/.local/share/shingo-nightly` for Nightly) |
| Database | `shingo.db` there, encrypted with SQLCipher; its key is in the Secret Service, or in `key.json` without one |
| Attachments and avatars | `attachments/` and `avatars/` there, encrypted too |
| Interface settings | `settings.ini` there |
| Launcher entry | `~/.local/share/applications/shingo.desktop` (`shingo-nightly.desktop`) |
| Icon | `~/.local/share/icons/hicolor/scalable/apps/shingo.svg` |

Shingo writes its launcher entry and icon only when there is no entry,
or when the one there is its own: one you installed is left alone.

## How it works

| Path | What |
|---|---|
| `core/` | The Rust core, `libshingocore.so`: Signal's service layer on [libsignal](https://github.com/signalapp/libsignal) |
| `calls/` | The calls library, `libshingocalls.so`: RingRTC and WebRTC, apart from the core because WebRTC has a BoringSSL of its own |
| `Shingo/SourceFiles/` | The Qt/C++ app |
| `Shingo/lib_*`, `Shingo/codegen`, `cmake/` | Telegram Desktop's [desktop-app](https://github.com/desktop-app) libraries, pinned to tdesktop v7.2.5 |
| `Shingo/ThirdParty/` | What those libraries build in: Hunspell, the QR code generator and others |
| `podman/` | The build container, and the release container for the AppImage |
| `docs/` | [How each subsystem works](docs/architecture.md) and the Signal Desktop code it follows |

The app sends the core commands and receives events, both as CBOR,
through five C functions (`Shingo/SourceFiles/core/core_api.h`). The
calls library works the same way (`Shingo/SourceFiles/calls/calls_api.h`),
and the app passes call signaling between the two, as Signal Desktop does
between libsignal and RingRTC. Anything that talks to Signal's servers or
keeps data follows Signal Desktop's code; only the interface is Shingo's
own.

## Tests

The core's tests run in the build container:

```sh
podman run --rm -v $PWD:$PWD \
  -v shingo-cargo-registry:/opt/cargo/registry \
  -v shingo-cargo-git:/opt/cargo/git -w $PWD/core \
  localhost/shingo-build:latest \
  cargo test --target-dir $PWD/build/Debug/cargo -p shingo-core
```

The calls library's run the same way from `calls/`, with
`--target-dir $PWD/build/Debug/calls-cargo`; they place a real call
within one process.

## Known limitations

- Linux on x86_64 only.
- Shingo reads your contacts and settings from Signal's storage service
  but never writes them, so it can't change your account on your other
  devices: nicknames, archived, pinned and muted chats set here stay on
  this computer.
- Not yet: stories, sending stickers, sending or forwarding contacts.
  Payments and donations show as a notice saying what came.

## License

AGPL-3.0, see [LICENSE](LICENSE). libsignal is AGPL-3.0 and the
desktop-app libraries are GPL-3.0, so the combined work is AGPL-3.0.

## Acknowledgements

- [Signal](https://signal.org): libsignal, RingRTC, and Signal Desktop,
  which Shingo follows for everything that talks to Signal.
- [Telegram Desktop](https://github.com/telegramdesktop/tdesktop) and its
  [desktop-app](https://github.com/desktop-app) libraries, which draw
  Shingo's interface.
- [LibreOffice's dictionaries](https://github.com/LibreOffice/dictionaries)
  and [Hunspell](https://hunspell.github.io) for spell checking.
- [Noto Color Emoji](https://github.com/googlefonts/noto-emoji), which
  Shingo's emoji are drawn from.
- The photographers whose public-domain and CC0 pictures fill the sample
  chats and the screenshots, listed in
  [`core/crates/shingo-core/dev/SOURCES.md`](core/crates/shingo-core/dev/SOURCES.md).
