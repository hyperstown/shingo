// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"

namespace Ui {
class GenericBox;
class RpWidget;
} // namespace Ui

namespace Window {

// Telegram's color themes as cards, like its Chat Settings: picking one
// shows it, switching night mode to its side.
[[nodiscard]] object_ptr<Ui::RpWidget> CreateThemeCards(
	not_null<QWidget*> parent);

// Signal's default chat color with Telegram's chat theme cards: the
// colors of chats that have none of their own.
void DefaultChatColorBox(not_null<Ui::GenericBox*> box);

// Telegram's interface scale slider with its percent: `chosen` gets the
// scale where it's let go.
[[nodiscard]] object_ptr<Ui::RpWidget> CreateScaleSlider(
	not_null<QWidget*> parent,
	Fn<void(int scale)> chosen);

} // namespace Window
