# Shingo

A native desktop client for [Signal](https://signal.org), built on Telegram
Desktop's UI toolkit instead of Electron. *Shingō* (信号) is Japanese for
"signal".

Shingo is an unofficial client: it is not made or endorsed by Signal.

## Status

Early. Implemented so far:

- Linking to a phone as a secondary device (QR code)
- Receiving 1:1 messages, including sealed sender, and messages you send
  from your phone
- Sending 1:1 text messages, mirrored to your phone
- Delivery and read status of the messages you send; chats you read on
  your phone are marked read here
- Contact names from Signal profiles
- A Telegram-style chat list and conversation view, and the side menu with
  your profile name and avatar
- Night mode (Telegram's Night theme)

Not yet: attachments and media, groups (messages arrive, but group names and
sending don't work yet), contacts from Signal's storage service, sealed
sender for outgoing messages, sending read receipts and read sync,
disappearing messages, reactions, edits, calls, stories. The local
database is not encrypted at rest yet.

## Building

The build runs in a podman container so the host only needs podman and the
Qt version the app links against. `lib_ui` uses Qt private APIs, so the
container is Manjaro stable and must have exactly the host's `qt6-base`;
the build script checks this.

```sh
git submodule update --init --recursive
scripts/build.sh            # Debug build into build/Debug
scripts/build.sh Release    # Release build into build/Release
scripts/build.sh shell      # a shell inside the build container
scripts/build.sh image      # rebuild the container image
```

The first build compiles libsignal and BoringSSL and takes several minutes.

Run it on the host with `build/Debug/shingo`. Data lives in
`~/.local/share/Shingo`.

## Layout

| Path | What |
|---|---|
| `core/` | Rust workspace: the Signal service layer on top of [libsignal](https://github.com/signalapp/libsignal) |
| `Shingo/SourceFiles/` | The Qt/C++ app |
| `Shingo/lib_*`, `Shingo/codegen`, `cmake/` | Telegram Desktop's [desktop-app](https://github.com/desktop-app) libraries, pinned to tdesktop v7.2.5 |
| `podman/` | The build container |

The Rust core builds into `libshingocore.so`. The UI sends it commands and
receives events, both as CBOR, through five C functions (see
`Shingo/SourceFiles/core/core_api.h`). The protocol code follows
[Signal-Desktop](https://github.com/signalapp/Signal-Desktop), which is the
reference for anything the official clients do.

## License

AGPL-3.0, see `LICENSE`. libsignal is AGPL-3.0 and the desktop-app
libraries are GPL-3.0, so the combined work is AGPL-3.0.
