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

struct SettingsActions {
	// Shows a box over the settings.
	Fn<void(object_ptr<Ui::BoxContent>)> showBox;
	// Our profile, from My Account.
	Fn<void()> showProfile;
};

// Telegram's Settings: a list of categories, each opening its page over
// it. The call devices are there once signed in, the tray settings where
// the desktop has a tray.
void SettingsBox(
	not_null<Ui::GenericBox*> box,
	bool trayAvailable,
	Calls::Devices *devices,
	SettingsActions actions);

} // namespace Window
