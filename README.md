# Shingo

A native desktop client for [Signal](https://signal.org), built on Telegram
Desktop's UI toolkit instead of Electron. *Shingō* (信号) is Japanese for
"signal".

Shingo is an unofficial client: it is not made or endorsed by Signal.

## Status

Early. Implemented so far:

- Linking to a phone as a secondary device (QR code), and keeping this
  device's encryption keys on Signal's server stocked and rotated like
  Signal Desktop does
- Transferring your message history when linking, like Signal Desktop:
  the phone offers it after scanning the code and sends an encrypted
  archive of your chats, with their messages, reactions, replies, edits,
  group notices and the recent attachments that are still on Signal's
  servers
- 1:1 and group conversations: receiving (including sealed sender),
  sending, and messages you send from your phone; group messages go
  sealed to everyone at once with a sender key, like Signal's apps
- Groups: names, avatars and members from Signal's group servers, and
  notices for group changes ("Alice added Bob"); creating groups with New
  Group in the side menu, with a photo if you like (people whose profile
  you can't see yet are invited, like Signal does); changing a group's photo, name and
  description (Edit in its info, when the group lets you), adding members
  (people whose profile you can't see yet are invited), and for admins
  making others admins, removing members and taking back invitations
  (right-click them in the members list); leaving it (Leave there or in
  the chat's menu, which also declines an invitation; the last admin
  picks a new one first). Invitations ask to be accepted like a message
  request. The group link (Group link in its info) turns on and off,
  with or without the admins' approval, and can be copied or reset;
  admins approve or deny who asked to join (right-click them). Clicking
  a signal.group link shows the group and joins it, or asks to, which
  can be taken back from the chat. Admins choose who can edit the group,
  add members and send messages (Permissions in its info), and a
  group's disappearing timer changes from its info or the composer
  like a 1:1 chat's.
  Blocking a group, or blocking or deleting its message request, leaves
  it, like Signal's "Block and Leave"
- Contacts and groups from Signal's storage service, with the names from
  your phone's address book (read only, Shingo never changes it)
- Profile names and avatars of the people you talk to
- Photos, videos, stickers and files: photos, stickers, videos and audio
  up to 20 MB download as they arrive, the rest when clicked; sending
  them from the attach button's menu (Photo or video, Document, Music,
  like Telegram's), by pasting or by dropping them on the chat; several
  photos and videos in a message show as an album, laid out like
  Telegram's (ten tiles, the last saying how many more); a viewer for
  photos and videos, which play there with a seek bar, going through an
  album or a chat's shared media with the arrows; GIFs loop in the chat
  while the window has the focus, like Signal-Desktop's
- Voice messages and audio files play in the chat, like Signal-Desktop's:
  the waveform (click it to seek), the time left, 1×, 1.5×, 2× and 0.5×
  speed, a dot on the ones you haven't played, and the next voice message
  plays after one ends. Playing one tells its sender and your other
  devices, as Signal does
- Formatting and mentions: bold, italic, strikethrough, monospace and
  spoilers (click to reveal), @mentions that open the person's profile,
  and clickable links; your own messages take formatting through the
  usual shortcuts (Ctrl+B, Ctrl+I...), the field's menu or `**markdown**`,
  and in groups "@" lists the members to mention, narrowed down as you
  type their name or number (Up, Down, Enter or Tab, Escape to close)
- Polls like Signal-Desktop's: the options with their votes as bars,
  click to vote (or take it back), View votes for who chose what, and End
  poll in the menu of yours; Poll in the attach menu of a group sends one
- Shared contacts as a card with their photo, name and number: click it
  for all their numbers, emails and addresses to copy, and Message opens
  a chat with them when they're on Signal
- View-once photos and videos open once, without saving, and are erased
  here and on your other devices; the sender sees them viewed
- Replies (click a quote to jump to the original; a reply to a photo or
  video sends a picture of it with the quote, like Signal's apps) and
  forwarding
- Pinned messages: Pin in a message's menu for 24 hours, 7 days, 30 days
  or for good (in groups, if you may edit the group's details), up to
  three a chat in a bar over it like Telegram's: click it to go to the
  message and on to the next pin, the cross unpins
- Group admins can delete anyone's message for everyone within a day,
  and messages an admin deleted say who
- Reactions: quick reactions in the message menu, the ones you used last
  first and then those you picked on your phone (Settings > Chat
  Settings turns the recent ones off), any other emoji from its "…"
  button, reaction pills under messages, and who reacted in groups
- Telegram's emoji panel by the composer: recent emoji, every emoji by
  category, search and skin tones (held or right-clicked)
- Spell checking like Telegram's (its lib_spellcheck with Hunspell):
  misspelled words underlined as you type, with suggestions, Add to
  Dictionary and Ignore word in the field's Spelling menu. The
  dictionaries come from LibreOffice's repository at a pinned commit and
  are checked against its hashes: the ones for your languages download
  by themselves (Settings), the rest from Manage dictionaries
- Voice messages like Telegram's: hold the microphone to record, release
  to send or away from the field to cancel, or drag up to the lock to
  keep recording hands free; sent as Signal-Desktop sends them (MP3 with
  the waveform)
- Link previews like Telegram's: the site, title, description and
  picture of a link under its message, as the sender's app made them.
  Writing a link shows its preview over the field (above a reply's),
  fetched straight from the website like Signal-Desktop does, and sends
  it with the message (the X leaves it out; Settings > Chat Settings >
  Generate link previews turns this off). Signal's own links show what
  Signal shows: a call link's name, a group invite's group, members and
  photo, and a sticker pack's title, author and cover. Editing a message
  shows its preview over the field, and a link added gets one; forwards
  take the preview along
- Editing your messages and deleting messages, for everyone or just for
  you (on all your devices); messages that failed to send just disappear.
  Edit history in an edited message's menu shows what it said before
- Disappearing messages: timers set on either side apply here, messages
  disappear on time (counting from when you read them), and you can set
  a chat's timer from the chat info or the composer's timer button
- Safety numbers: compare them (or scan the code) from View safety number
  in the chat info and mark contacts verified, synced with your phone
  both ways; a notice when a contact's safety number changes, and a
  prompt before sending to a verified contact whose number changed
- Signal's chat settings in Telegram's chat info: Mute, Color (the
  bubbles' colors, in Telegram's theme panel) and Nickname buttons under
  the photo, groups in
  common, and Block and Report spam (their confirm buttons count down
  two seconds). Blocking syncs with your phone and drops the person's
  messages; reports go to Signal with their latest messages. Nicknames
  and notes from your phone show here; ones set here stay on this
  computer, as Shingo doesn't change the storage service
- Who saw your messages and when, in the message menu, like Telegram
- Delivery and read status of the messages you send, read receipts for
  messages you read (if your account sends them), and read state synced
  with your phone both ways
- Voice and video calls with your contacts, through Signal's own calling
  library (RingRTC), in a call window like Telegram's: the phone button
  in a chat's header, or Video call in its menu. Mute, camera and
  sharing your screen (on Wayland the desktop asks which screen or
  window); calls answered or declined on your phone stop ringing here.
  Calls from people you haven't accepted don't ring, like in Signal, and
  calls with people outside your contacts go through Signal's relay so
  they don't learn your IP address (Settings > Always relay calls does
  that for everyone)
- Group calls through Signal's call server: Telegram's group call button
  in a group's header starts or joins its call, ringing the members of
  groups under 16 like Signal; a bar over the chat shows when its call
  is on, with Join, and incoming rings come with Decline and Accept. The
  call window shows everyone in a grid, with their video or photo, who
  is muted and who speaks, and has the same camera, screen sharing and
  mute controls
- Call links: Create Call Link in Calls makes one, shown like Telegram's
  call link box with Copy and Share; anyone with the link can join, or
  ask to join while "Approve new members" is on, and you let them in from
  the call window. Clicking a signal.link/call link in a chat joins its
  call, and links made on your phone show in Calls too
- Settings in Telegram's categories, with this device's name as your
  phone has it (renaming it there shows here). Settings > Calls has
  Signal's call settings: turning incoming calls and calling sounds off,
  and the speakers, microphone and camera calls use; the arrows on a
  call's mute and camera buttons switch them during the call, like
  Telegram's
- Call history like Telegram's: calls show in their chat as call
  messages (click one to call back), a bar over the chats while a call
  goes on, and Calls in the side menu lists them all. It syncs with your
  phone both ways, including calls from the message history it sends
  when linking, and clearing it clears it on your phone too
- Desktop notifications with Signal's sound, inline replies on KDE
  Plasma, and chats you muted on your phone staying quiet
- A notification cooldown (Settings, off by default): a chat that gets
  many messages notifies for the first one and stays quiet for 30 seconds
  to 10 minutes, or until you read it; mentions and replies to you still
  notify
- A taskbar badge with the unread count, and a tray icon with it if you
  turn on Show tray icon in Settings (side menu): then closing the window
  keeps Shingo running in the tray, otherwise it quits
- A chat info column like Telegram's (click the chat header): the
  contact's number and About line or the group's description, shared
  photos, videos, files and voice messages, group members with their
  profiles, and muting (on this computer only; mutes from the phone
  apply too)
- Search in the chat list for chats, contacts (to start a chat with
  anyone in your contacts) and messages, which open scrolled to the
  message; or in one chat with the search button in its header (Ctrl+F),
  stepping through what it found with the arrow keys
- The chat's menu (⋮ in its header), like Telegram's: muting, a
  wallpaper for the chat (Telegram's patterns over a gradient, a color or
  a picture; on this computer only, like the chat's color), clearing the
  chat's history and
  deleting the chat, which deletes its messages on your phone and other
  devices too, the way Signal does
- Exporting a chat's history like Telegram does: HTML pages that look
  like Telegram's export, or JSON in Telegram's format, with the photos,
  videos, voice messages, stickers, GIFs and files you pick (downloading
  the ones not downloaded yet)
- Chats archived on your phone sit behind an "Archived chats" row, like
  Telegram's archive, and come back on a new message the way Signal does
  it
- Telegram's menu on a chat in the list: open it in a window of its own,
  archive, pin (up to 4, like Signal; chats pinned on your phone come
  pinned), mute, mark as unread or read, clear history and delete.
  Archiving, pinning and marking stay on this computer, like muting,
  while what you change on your phone still comes through
- A Telegram-style chat list and conversation view, and Telegram's side
  menu: My Profile (with your username and About line; your name, About
  line and profile picture change right there, and on your phone too),
  Contacts (your
  Signal contacts, to open a chat with anyone in them), Saved Messages
  (Note to Self), Settings and Night mode.
  Settings > Appearance has the color themes under two tabs: Standard,
  with Light and Dark in Signal's colors (the default), Dawn, a peach to
  rose gradient behind frosted panels, and Dusk, the night after it,
  dark plum with the set sun's glow along the left side and a fainter
  one in the bottom right corner; and Telegram- like, Telegram Desktop's
  Classic, Day, Tinted and Night. Picking one switches night mode to its
  side. Night mode follows the desktop's dark mode as it changes unless
  you turn that off; there's also the default chat color for chats
  without their own, Blur behind messages, which frosts a chat's
  wallpaper behind the messages and notices that let it through, and
  Telegram's zoom level (interface scale, applied after a restart)

Not yet: stories, sending or forwarding contacts, sending view-once media.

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
Calls use Signal's [RingRTC](https://github.com/signalapp/ringrtc), whose
build downloads Signal's prebuilt WebRTC (checked against its checksum)
into `build/webrtc`.

Run it on the host with `build/Debug/shingo`. What you build yourself is
Shingo Nightly: its data lives in `~/.local/share/shingo-nightly`, apart
from a release's in `~/.local/share/Shingo`, so you can try a build
without touching the account you use day to day. Only
`scripts/release.sh` makes Shingo itself. The database and files are
encrypted with a key kept in the system keychain (KWallet, GNOME Keyring
or another Secret Service). Like Telegram Desktop, Shingo writes a
`shingo.desktop` entry (`shingo-nightly.desktop` for Nightly) and icon
to `~/.local/share` when there is none, pointing at wherever it runs
from and with the icon of the version that last ran; the taskbar needs
the entry for the unread count. An installed entry is left alone.

To get Shingo Nightly into your application launcher with its icon:

```sh
scripts/build.sh Release
scripts/install.sh Release      # into ~/.local; PREFIX=... for elsewhere
scripts/install.sh uninstall
```

### Release AppImage

The builds above only run with the host's own Qt. For releases,
`scripts/release.sh` builds an AppImage that carries its own Qt, in a
container of its own: AlmaLinux 9, whose C library (glibc 2.34) is older
than those of the distributions in use, with Qt's official binaries of
the same Qt version. It runs without Qt installed on Ubuntu 22.04,
Debian 12, Fedora, Arch and openSUSE Tumbleweed.

```sh
scripts/release.sh          # build/AppImage/Shingo-<version>-x86_64.AppImage
scripts/release.sh shell    # a shell inside the release container
scripts/release.sh image    # rebuild the release image
```

## Layout

| Path | What |
|---|---|
| `core/` | Rust workspace: the Signal service layer on top of [libsignal](https://github.com/signalapp/libsignal) |
| `calls/` | Rust library for calls: RingRTC and WebRTC, apart from the core because WebRTC has a BoringSSL of its own |
| `Shingo/SourceFiles/` | The Qt/C++ app |
| `Shingo/lib_*`, `Shingo/codegen`, `cmake/` | Telegram Desktop's [desktop-app](https://github.com/desktop-app) libraries, pinned to tdesktop v7.2.5 |
| `Shingo/ThirdParty/` | What those libraries build in: Hunspell, the QR code generator and others |
| `podman/` | The build container, and the release container for the AppImage |
| `docs/` | How the subsystems work (`architecture.md`) |

The Rust core builds into `libshingocore.so`. The UI sends it commands and
receives events, both as CBOR, through five C functions (see
`Shingo/SourceFiles/core/core_api.h`). Calls build into
`libshingocalls.so`, which works the same way
(`Shingo/SourceFiles/calls/calls_api.h`); the UI passes call signaling
between the two, as Signal Desktop does between libsignal and RingRTC. The protocol code follows
[Signal-Desktop](https://github.com/signalapp/Signal-Desktop), which is the
reference for anything the official clients do.

## License

AGPL-3.0, see `LICENSE`. libsignal is AGPL-3.0 and the desktop-app
libraries are GPL-3.0, so the combined work is AGPL-3.0.
