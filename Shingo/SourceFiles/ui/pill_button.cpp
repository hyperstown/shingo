// This file is part of Shingo, a native Signal client.
#include "ui/pill_button.h"

#include "ui/effects/ripple_animation.h"
#include "ui/painter.h"
#include "styles/style_window.h"

namespace Ui {

PillButton::PillButton(
	QWidget *parent,
	rpl::producer<QString> &&text,
	const style::SettingsButton &st)
: PillButton(
	parent,
	std::move(text),
	st,
	st::pillButtonMargin,
	st::pillButtonRadius) {
}

PillButton::PillButton(
	QWidget *parent,
	rpl::producer<QString> &&text,
	const style::SettingsButton &st,
	const style::margins &margins,
	int radius)
: SettingsButton(parent, std::move(text), st)
, _margins(margins)
, _radius(radius) {
}

void PillButton::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto over = (isOver() || isDown()) && !isDisabled();
	p.fillRect(e->rect(), st().textBg);
	if (over) {
		PaintPill(p, rect(), _margins, _radius, st().textBgOver);
	}
	paintRipple(p, 0, 0);
	paintText(p, over, width());
	paintToggle(p, width());
}

QImage PillButton::prepareRippleMask() const {
	return PillRippleMask(size(), _margins, _radius);
}

void PaintPill(
		QPainter &p,
		QRect rect,
		const style::margins &margins,
		int radius,
		const style::color &color) {
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(Qt::NoPen);
	p.setBrush(color);
	p.drawRoundedRect(rect.marginsRemoved(margins), radius, radius);
}

QImage PillRippleMask(
		QSize size,
		const style::margins &margins,
		int radius) {
	return RippleAnimation::MaskByDrawer(size, false, [&](QPainter &p) {
		p.drawRoundedRect(
			QRect(QPoint(), size).marginsRemoved(margins),
			radius,
			radius);
	});
}

} // namespace Ui
