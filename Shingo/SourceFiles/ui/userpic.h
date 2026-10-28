// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/style/style_core_types.h"

namespace Ui {

// The color a person or group gets for their initials and their name in
// groups.
[[nodiscard]] int PeerColorIndex(const QString &id);
[[nodiscard]] const style::color &PeerNameColor(const QString &id);

// A colored circle with the first letters of the name.
void PaintInitialsUserpic(
	QPainter &p,
	QRect rect,
	const QString &id,
	const QString &name);

// Note to Self: a note on the saved messages color.
void PaintNotesUserpic(QPainter &p, QRect rect);

// A photo cut to a circle `size` across, scaled with all its pixels
// averaged and with smooth edges.
[[nodiscard]] QImage PrepareUserpic(const QImage &original, int size);

// A photo already cut to a circle of the rect's size, or initials if
// there is none.
void PaintUserpic(
	QPainter &p,
	QRect rect,
	const QImage &circle,
	const QString &id,
	const QString &name);

} // namespace Ui
