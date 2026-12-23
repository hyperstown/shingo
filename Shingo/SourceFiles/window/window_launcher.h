// This file is part of Shingo, a native Signal client.
#pragma once

namespace Window {

// Makes sure the desktop has an entry for Shingo: the taskbar finds the
// window's unread count and icon through it. Like Telegram Desktop's
// InstallLauncher, an entry someone installed is left alone, and one we
// wrote follows the binary, or its AppImage, to wherever it runs from,
// with this version's icon.
void InstallLauncher();

// Makes links of this scheme open Shingo. For just before one is needed:
// Signal-Desktop takes its schemes each time it starts, and Shingo and
// Shingo Nightly want the same ones.
void HandleLinks(const QString &scheme);

} // namespace Window
