# Roadmap

What's left before 1.0. Items go once they're done.

## Before going public

- About box: version, AGPL notice, link to the source.
- Licence texts of the libraries the AppImage bundles.
- `SECURITY.md`, pointing to GitHub's private vulnerability reporting.
- `vX.Y.Z` tags on the `Version` commits.
- Check Signal's terms for third-party apps.
- Rate limits (413, 429) and captcha challenges (428), like
  Signal-Desktop.

## Releases

- GitHub Actions: build the AppImage on a version tag and attach it to
  the release.
- AUR: `shingo-bin` from the release's AppImage.
- Flathub.

## Features

- Sending stickers.
- Sending and forwarding contacts.
- Stories.

## Signal-Desktop parity

Still to check against Signal-Desktop's code:

- Attachment uploads: CDN 2 and 3, resuming, retries.
- Sending: retries, unregistered recipients, receipts and syncs.
- Asking for a resend when a message doesn't decrypt.
- Pre-key refills and key rotation.
- When profiles are refreshed, and people without a profile key.
- Groups: change logs, credentials.
- When the storage service is read.
- Linking: capabilities, device name, contacts sync, being unlinked.
- Calls, link previews, stickers, the history import.
- Disappearing messages and deletes.

## Ongoing

- Keep libsignal and RingRTC at Signal-Desktop's versions.
