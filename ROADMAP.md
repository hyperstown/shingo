# Before 1.0

What Shingo still needs before a 1.0 release. Items are removed once they
are done.

## Blockers

None left: what follows is getting releases out, then what daily use
asks for.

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

- Group admins' deletes and pinned messages are left out.
- Answering a retry request by sending the message again: it needs a
  log of what we sent, like Signal-Desktop's sendLog. For now the
  device gets our sender key again with the next message.
- Group call messages (CallMessage.opaque) still go to each member one
  by one.

## Not code

- Keeping libsignal and RingRTC at Signal-Desktop's versions: Signal
  retires old protocol versions and clients.
- Signal's terms and trademark rules for third-party apps using its
  servers, checked before a public release.
