// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"

namespace Calls {
class Devices;
} // namespace Calls

namespace Ui {
class BoxContent;
class GenericBox;
} // namespace Ui

namespace Window {

// Notification, call, tray and spell checking preferences. `showBox`
// shows a box over this one; the call devices are there once signed in.
void SettingsBox(
	not_null<Ui::GenericBox*> box,
	bool trayAvailable,
	Calls::Devices *devices,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox);

} // namespace Window
