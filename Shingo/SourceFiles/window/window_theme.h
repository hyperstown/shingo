// This file is part of Shingo, a native Signal client.
#pragma once

namespace Window::Theme {

// Applies the desktop's dark mode, or the saved day / night choice, and
// follows the desktop from then on; call before creating widgets.
void Start();

[[nodiscard]] bool IsNightMode();
[[nodiscard]] rpl::producer<bool> IsNightModeValue();
// While night mode follows the desktop it can't be switched by hand.
void SetNightMode(bool night);

[[nodiscard]] bool AutoNightMode();
void SetAutoNightMode(bool enabled);

// The chat background for the current mode, small: draw it scaled.
[[nodiscard]] QImage ChatBackground();

} // namespace Window::Theme
