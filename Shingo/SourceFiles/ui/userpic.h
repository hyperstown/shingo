// This file is part of Shingo, a native Signal client.
#pragma once

namespace Ui {

// A colored circle with the first letters of the name, until we load
// real avatars from profiles.
void PaintInitialsUserpic(
	QPainter &p,
	QRect rect,
	const QString &id,
	const QString &name);

// The photo cut to a circle, or initials if there is none.
void PaintUserpic(
	QPainter &p,
	QRect rect,
	const QImage &photo,
	const QString &id,
	const QString &name);

} // namespace Ui
