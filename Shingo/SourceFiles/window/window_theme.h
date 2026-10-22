// This file is part of Shingo, a native Signal client.
#pragma once

namespace Window::Theme {

// Applies the saved day / night choice; call before creating widgets.
void Start();

[[nodiscard]] bool IsNightMode();
[[nodiscard]] rpl::producer<bool> IsNightModeValue();
void SetNightMode(bool night);

// The chat background for the current mode, small: draw it scaled.
[[nodiscard]] QImage ChatBackground();

} // namespace Window::Theme
