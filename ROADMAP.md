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

None left; what turns up in daily use goes here.

## Signal-Desktop parity

Everything that talks to Signal's servers or keeps data is checked
against Signal-Desktop's code and brought in line: endpoints, headers,
timeouts, retries, queues, what is kept and when it goes. Done so far:
the HTTPS layer, attachment downloads and how profiles are fetched.
Still to check:

- How Shingo names itself: Desktop sends `User-Agent:
  Signal-Desktop/<version> Linux <release>` and `X-Signal-Agent: OWD`
  (the official desktop app); Shingo sends `Shingo/<version> Linux`.
  Copying Desktop's would pass Shingo off as the official app, which is
  a question for Signal's terms.
- Attachment uploads: upload forms, CDN 2 and 3 (resumable), retries.
- Sending: retries and backoff, rate limits and captcha challenges,
  unregistered recipients, receipts and syncs.
- Receiving: what we answer when a message doesn't decrypt (Desktop
  sends a retry request), acknowledging envelopes, the queue at
  startup.
- Keys: when pre-keys are refilled and signed and Kyber keys rotated.
- Profiles: fetched like Desktop now; still to check is when (Desktop
  refreshes them routinely and for a group's members when it opens), and
  people without a profile key, whom Desktop fetches unversioned.
- Groups: fetching changes (logs) or whole groups, credentials.
- Storage service: when it's read, manifests.
- Linking and the device: capabilities, device name, contacts sync,
  noticing we were unlinked.
- Calls: relays, call messages, group calls, call links.
- Link previews and stickers.
- The transferred history's import.
- What's kept locally and when it goes: disappearing messages, deletes.

## Not code

- Keeping libsignal and RingRTC at Signal-Desktop's versions: Signal
  retires old protocol versions and clients.
- Signal's terms and trademark rules for third-party apps using its
  servers, checked before a public release.
