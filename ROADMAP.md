# Before 1.0

What Shingo still needs before a 1.0 release. Items are removed once they
are done.

## Blockers

None left: what follows is making the repository public and getting
releases out, then what daily use asks for.

## Before the repository goes public

- An About box in Settings: the version, that Shingo is free software
  under the AGPL with no warranty, and a link to its source, which the
  AGPL asks an interactive program to show (section 5d); with the
  licences of the libraries it's built on.
- The licence texts of what the AppImage bundles, which it carries none
  of now: Qt, FFmpeg, OpenSSL, ICU, GLib, PulseAudio, the codecs and the
  rest of `usr/lib`, next to Shingo's own.
- `SECURITY.md`: report vulnerabilities privately, through GitHub's
  private vulnerability reporting.
- A `vX.Y.Z` tag on each `Version X.Y.Z` commit from 0.9.6 on, which the
  release workflow below builds from; 0.9.6's AppImage is attached to its
  release by hand.
- Signal's terms and trademark rules for third-party apps using its
  servers, checked.
- Rate limits and captcha challenges, from the Sending check below:
  more people means more of them, and Shingo handles neither yet. Desktop
  waits out the `Retry-After` of a 413 or 429
  (`sleepForRateLimitRetryAfterTime`) and asks for a captcha on a 428
  (`challenge.dom.ts`).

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

What the README lists as not there yet:

- Sending stickers: a picker with the installed packs. Receiving them
  works.
- Sending and forwarding shared contacts; they show as a card already.
- Stories: viewing them, then posting.

## Signal-Desktop parity

Everything that talks to Signal's servers or keeps data is checked
against Signal-Desktop's code and brought in line: endpoints, headers,
timeouts, retries, queues, what is kept and when it goes. Done so far:
the HTTPS layer, attachment downloads, how profiles are fetched, and
incoming envelopes, stored in batches and acknowledged once committed
(`decryptAndCacheBatch`), with notifications held until the queue is
empty.

One difference stays on purpose: Shingo names itself `User-Agent:
Shingo/<version> Linux`, where Desktop sends `Signal-Desktop/<version>
Linux <release>` and `X-Signal-Agent: OWD`, which would pass Shingo off
as the official app. It's one place to change if it ever matters.

Still to check:

- Attachment uploads: upload forms, CDN 2 and 3 (resumable), retries.
- Sending: retries and backoff, rate limits and captcha challenges,
  unregistered recipients, receipts and syncs.
- Receiving: what we answer when a message doesn't decrypt (Desktop
  sends a retry request; Shingo answers other people's, but sends none).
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
