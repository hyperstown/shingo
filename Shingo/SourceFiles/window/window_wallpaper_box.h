// This file is part of Shingo, a native Signal client.
#pragma once

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Window {

// Telegram's "Choose a Wallpaper" for one chat: a picture from a file or
// one of the presets; picking one sets it.
void WallpaperBox(
	not_null<Ui::GenericBox*> box,
	const QString &conversationId);

} // namespace Window
