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

// Telegram's color themes (window_themes_embedded.cpp): two for the day,
// two for night mode, which switches between the chosen ones.
enum class ColorTheme {
	Classic,
	Day,
	Tinted,
	Night,
};
[[nodiscard]] bool IsNightTheme(ColorTheme theme);
[[nodiscard]] ColorTheme CurrentColorTheme();
// Shows the theme, in night mode or not as it is; night mode stops
// following the desktop if that would undo it.
void ChooseColorTheme(ColorTheme theme);

// The chat background for the current mode, small: draw it scaled.
[[nodiscard]] QImage ChatBackground();

} // namespace Window::Theme
