// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"

namespace Ui {
class BoxContent;
class GenericBox;
} // namespace Ui

namespace Window {

// Notification, tray and spell checking preferences. `showBox` shows a box
// over this one.
void SettingsBox(
	not_null<Ui::GenericBox*> box,
	bool trayAvailable,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox);

} // namespace Window
