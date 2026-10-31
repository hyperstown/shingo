// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"

namespace Calls {
class Devices;
} // namespace Calls

namespace Core {
class Service;
} // namespace Core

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

// Telegram's Settings: our picture and name over a list of categories,
// each opening its page over it. Our profile and the call devices are
// there once signed in, the tray settings where the desktop has a tray.
void SettingsBox(
	not_null<Ui::GenericBox*> box,
	bool trayAvailable,
	Core::Service *service,
	Calls::Devices *devices,
	SettingsActions actions);

// Telegram's settings top bar over a box without buttons at the bottom:
// back to the box under it when `back`, the title, and closing all of
// the boxes. Top buttons added after it go left of close.
void SetupSettingsHeader(
	not_null<Ui::GenericBox*> box,
	const QString &title,
	bool back);

} // namespace Window
