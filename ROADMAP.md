# Before 1.0

What Shingo still needs before a 1.0 release. Items are removed once they
are done.

## Blockers

- **No message lost or cut short.**
  - Messages Shingo can't show yet (polls, shared contacts, payments,
    gift badges) are dropped without a trace; they need a notice that
    something arrived.
  - Long messages: Signal sends texts over about 2 KB as a short body
    plus the full text as a `text/x-signal-plain` attachment. Shingo shows
    the short body and a stray file, and sends long texts unsplit.
- **Sealed sender for the messages we send.** Shingo receives sealed
  messages but sends unsealed ones, so Signal's server learns who writes
  to whom (`core/crates/shingo-core/src/outgoing.rs`).
- **Encryption at rest.** The database and attachments are stored in the
  clear; Signal Desktop encrypts its database with a key kept in the
  system keychain.
- **Message requests.** Chats from people who aren't contacts go straight
  into the list, without Accept / Block / Delete, and get read receipts
  right away. Signal holds back read receipts, typing indicators and our
  profile until the request is accepted.

## Publishing

`scripts/release.sh` builds the AppImage; what's left is getting it to
people, in stages:

- GitHub releases: once the repository is public, a GitHub Actions
  workflow runs `scripts/release.sh` when a version tag is pushed and
  attaches the AppImage to the release with checksums. The release image
  goes to GitHub's container registry and Cargo's downloads and WebRTC
  are cached, so builds don't start from nothing.
- AUR: `shingo-bin`, repackaging the release's AppImage, so Arch's Qt
  updates don't break it; the release workflow updates it over SSH (an
  AUR key in the repository's secrets). Maybe later a source package or
  `-git`, which need rebuilding with each Qt update and a release tarball
  with the submodules, as GitHub's own leaves them out.
- Flathub: a Flatpak on the KDE runtime; Flathub builds it itself and its
  tooling proposes updates for new releases.

## Expected in daily use

- Playing voice messages and videos in the app (they open in another app).
- Typing indicators, both ways.
- Managing groups: adding and removing members, the name, avatar and
  description, admins, invite links and join requests, accepting invites.
- Mentioning people from the composer.
- Sender keys for messages to groups (they go to each member one by one,
  which is slow in big groups).
- Photo albums laid out as a grid, edit history, thumbnails in the
  replies we send, animated GIFs, a group's avatar when creating it.

## Not code

- Keeping libsignal and RingRTC at Signal-Desktop's versions: Signal
  retires old protocol versions and clients.
- Signal's terms and trademark rules for third-party apps using its
  servers, checked before a public release.
