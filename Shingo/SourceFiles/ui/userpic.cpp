// This file is part of Shingo, a native Signal client.
#include "ui/userpic.h"

#include "ui/image/image_prepare.h"
#include "ui/painter.h"

#include "styles/palette.h"
#include "styles/style_dialogs.h"

namespace Ui {
namespace {

void FillGradientCircle(
		QPainter &p,
		QRect rect,
		const style::color &top,
		const style::color &bottom) {
	auto hq = PainterHighQualityEnabler(p);
	auto gradient = QLinearGradient(rect.topLeft(), rect.bottomLeft());
	gradient.setStops({ { 0., top->c }, { 1., bottom->c } });
	p.setPen(Qt::NoPen);
	p.setBrush(gradient);
	p.drawEllipse(rect);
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

constexpr auto kColorCount = 7;

} // namespace

int PeerColorIndex(const QString &id) {
	// FNV-1a, so colors don't change between runs like qHash seeds do.
	auto hash = uint32(2166136261U);
	for (const auto ch : id) {
		hash = (hash ^ ch.unicode()) * 16777619U;
	}
	return int(hash % kColorCount);
}

const style::color &PeerNameColor(const QString &id) {
	const style::color *colors[kColorCount] = {
		&st::historyPeer1NameFg,
		&st::historyPeer2NameFg,
		&st::historyPeer3NameFg,
		&st::historyPeer4NameFg,
		&st::historyPeer5NameFg,
		&st::historyPeer6NameFg,
		&st::historyPeer7NameFg,
	};
	return *colors[PeerColorIndex(id)];
}

void PaintInitialsUserpic(
		QPainter &p,
		QRect rect,
		const QString &id,
		const QString &name) {
	const style::color *colors[kColorCount][2] = {
		{ &st::historyPeer1UserpicBg, &st::historyPeer1UserpicBg2 },
		{ &st::historyPeer2UserpicBg, &st::historyPeer2UserpicBg2 },
		{ &st::historyPeer3UserpicBg, &st::historyPeer3UserpicBg2 },
		{ &st::historyPeer4UserpicBg, &st::historyPeer4UserpicBg2 },
		{ &st::historyPeer5UserpicBg, &st::historyPeer5UserpicBg2 },
		{ &st::historyPeer6UserpicBg, &st::historyPeer6UserpicBg2 },
		{ &st::historyPeer7UserpicBg, &st::historyPeer7UserpicBg2 },
	};
	const auto &pair = colors[PeerColorIndex(id)];
	FillGradientCircle(p, rect, *pair[0], *pair[1]);

	auto hq = PainterHighQualityEnabler(p);
	auto font = st::semiboldFont->f;
	font.setPixelSize(std::max(rect.height() * 2 / 5, 1));
	p.setFont(font);
	p.setPen(st::historyPeerUserpicFg);
	p.drawText(rect, Initials(name), QTextOption(Qt::AlignCenter));
}

void PaintNotesUserpic(QPainter &p, QRect rect) {
	FillGradientCircle(
		p,
		rect,
		st::historyPeerSavedMessagesBg,
		st::historyPeerSavedMessagesBg2);
	st::dialogsNotesUserpic.paintInCenter(p, rect);
}

QImage PrepareUserpic(const QImage &original, int size) {
	const auto ratio = style::DevicePixelRatio();
	const auto side = std::min(original.width(), original.height());
	const auto square = original.copy(
		(original.width() - side) / 2,
		(original.height() - side) / 2,
		side,
		side);
	// Scaling the image averages all of its pixels, unlike painting it
	// smaller; the circle's mask has smooth edges, unlike a clip.
	auto result = Images::Circle(square.scaled(
		QSize(size, size) * ratio,
		Qt::IgnoreAspectRatio,
		Qt::SmoothTransformation));
	result.setDevicePixelRatio(ratio);
	return result;
}

void PaintUserpic(
		QPainter &p,
		QRect rect,
		const QImage &circle,
		const QString &id,
		const QString &name) {
	if (circle.isNull()) {
		PaintInitialsUserpic(p, rect, id, name);
	} else {
		p.drawImage(rect.topLeft(), circle);
	}
}

} // namespace Ui
