// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/style/style_core_types.h"

namespace Ui {

// Telegram's typing animation, three dots growing in turn, from tdesktop's
// ui/effects/send_action_animations.cpp.
[[nodiscard]] int TypingDotsWidth();

// Paints the dots of the moment `now` before text with its baseline at
// `baseline`.
void PaintTypingDots(
	QPainter &p,
	const style::color &color,
	int x,
	int baseline,
	crl::time now);

} // namespace Ui
