// This file is part of Shingo, a native Signal client.
#pragma once

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Window {

// Notification and tray preferences.
void SettingsBox(not_null<Ui::GenericBox*> box, bool trayAvailable);

} // namespace Window
