// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/style/style_core_types.h"

namespace Ui {

class SettingsButton;

// Puts an icon at the button's `iconLeft`, centered vertically.
void AddButtonIcon(not_null<SettingsButton*> button, const style::icon &icon);

} // namespace Ui
