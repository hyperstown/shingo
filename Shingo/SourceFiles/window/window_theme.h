// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/style/style_core_types.h"

namespace Ui {
class RpWidget;
} // namespace Ui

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

// The color themes, each family with two for the day and two for night
// mode, which switches between the chosen ones: Shingo's own, after
// Signal's colors, and Telegram's (window_themes_embedded.cpp).
enum class ColorTheme {
	Light,
	Dawn,
	Dark,
	Dusk,
	Classic,
	Day,
	Tinted,
	Night,
};
[[nodiscard]] bool IsNightTheme(ColorTheme theme);
// Shingo's own family, the first of the theme picker's tabs.
[[nodiscard]] bool IsStandardTheme(ColorTheme theme);
[[nodiscard]] ColorTheme CurrentColorTheme();
// Shows the theme, in night mode or not as it is; night mode stops
// following the desktop if that would undo it.
void ChooseColorTheme(ColorTheme theme);

// The chat background for the current mode, small: draw it scaled.
[[nodiscard]] QImage ChatBackground();

// Dawn's and Dusk's gradients span the window, behind its panels,
// which paint their part of it and then their color over it.
[[nodiscard]] bool HasBackdrop();
void PaintBackdrop(QPainter &p, not_null<QWidget*> widget, QRect clip);
// Fills a panel with `color`, over the backdrop when there is one.
void FillPanel(
	QPainter &p,
	not_null<QWidget*> widget,
	QRect clip,
	const style::color &color);
// A thin line around a floating card, which shows it apart from a light
// background.
void PaintCardOutline(QPainter &p, QRect rect, int radius);
// The same for a panel with round corners, smooth at their edges.
void FillRoundedPanel(
	QPainter &p,
	not_null<QWidget*> widget,
	QRect rect,
	int radius,
	const style::color &color);
// The backdrop of `theme` as big as `size`, null for themes without one.
[[nodiscard]] QImage BackdropImage(ColorTheme theme, QSize size);

// A bar flush with the window's edge (the chat list, a header) casts the
// floating cards' shadow on what's beside it: a strip, along the bar's
// right side or under it, as thick as `EdgeShadowExtent()`, that the
// mouse goes through.
enum class EdgeShadowSide {
	Right,
	Bottom,
};
[[nodiscard]] not_null<Ui::RpWidget*> CreateEdgeShadow(
	not_null<QWidget*> parent,
	EdgeShadowSide side);
[[nodiscard]] int EdgeShadowExtent(EdgeShadowSide side);

} // namespace Window::Theme
