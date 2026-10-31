// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/unique_qptr.h"

namespace Ui {
class PopupMenu;
} // namespace Ui

namespace Calls {

class Devices;

// The menu of a call's devices from the arrow on its mute button (the
// speakers and microphone) or camera button, opening up from `button`,
// like Telegram's (calls/ui/calls_device_menu.cpp).
[[nodiscard]] base::unique_qptr<Ui::PopupMenu> ShowDevicesMenu(
	not_null<QWidget*> button,
	not_null<Devices*> devices,
	bool camera);

} // namespace Calls
