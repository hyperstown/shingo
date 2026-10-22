// This file is part of Shingo, a native Signal client.
#include "ui/userpic.h"

#include "ui/painter.h"

#include <QtGui/QPainterPath>
#include "styles/palette.h"

namespace Ui {
namespace {

[[nodiscard]] const style::color &UserpicColor(const QString &id) {
	const style::color *colors[] = {
		&st::historyPeer1UserpicBg,
		&st::historyPeer2UserpicBg,
		&st::historyPeer3UserpicBg,
		&st::historyPeer4UserpicBg,
		&st::historyPeer5UserpicBg,
		&st::historyPeer6UserpicBg,
		&st::historyPeer7UserpicBg,
	};
	return *colors[qHash(id) % std::size(colors)];
}

[[nodiscard]] QString Initials(const QString &name) {
	const auto words = name.split(' ', Qt::SkipEmptyParts);
	auto result = QString();
	for (const auto &word : words) {
		const auto letter = word.at(0);
		if (!letter.isLetterOrNumber()) {
			continue;
		}
		result += letter.toUpper();
		if (result.size() == 2) {
			break;
		}
	}
	if (result.isEmpty() && !name.isEmpty()) {
		result = name.at(0);
	}
	return result;
}

} // namespace

void PaintInitialsUserpic(
		QPainter &p,
		QRect rect,
		const QString &id,
		const QString &name) {
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(Qt::NoPen);
	p.setBrush(UserpicColor(id));
	p.drawEllipse(rect);

	auto font = st::semiboldFont->f;
	font.setPixelSize(std::max(rect.height() * 2 / 5, 1));
	p.setFont(font);
	p.setPen(st::historyPeerUserpicFg);
	p.drawText(rect, Initials(name), QTextOption(Qt::AlignCenter));
}

void PaintUserpic(
		QPainter &p,
		QRect rect,
		const QImage &photo,
		const QString &id,
		const QString &name) {
	if (photo.isNull()) {
		PaintInitialsUserpic(p, rect, id, name);
		return;
	}
	auto hq = PainterHighQualityEnabler(p);
	auto clip = QPainterPath();
	clip.addEllipse(rect);
	p.save();
	p.setClipPath(clip);
	const auto side = std::min(photo.width(), photo.height());
	const auto source = QRect(
		(photo.width() - side) / 2,
		(photo.height() - side) / 2,
		side,
		side);
	p.drawImage(rect, photo, source);
	p.restore();
}

} // namespace Ui
