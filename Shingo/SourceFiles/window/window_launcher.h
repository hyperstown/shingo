// This file is part of Shingo, a native Signal client.
#pragma once

namespace Window {

// Makes sure the desktop has an entry for Shingo: the taskbar finds the
// window's unread count and icon through it. Like Telegram Desktop's
// InstallLauncher, an entry someone installed is left alone, and one we
// wrote follows the binary, or its AppImage, to wherever it runs from,
// with this version's icon.
void InstallLauncher();

} // namespace Window
