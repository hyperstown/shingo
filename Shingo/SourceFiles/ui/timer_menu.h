// This file is part of Shingo, a native Signal client.
#pragma once

namespace Ui {

class PopupMenu;

// Signal's choices for the disappearing message timer, from
// Signal-Desktop's ts/util/expirationTimer.std.ts, with the current one
// marked. `chosen` gets seconds, 0 for off.
void FillTimerMenu(
	not_null<PopupMenu*> menu,
	int current,
	Fn<void(int)> chosen);

} // namespace Ui
