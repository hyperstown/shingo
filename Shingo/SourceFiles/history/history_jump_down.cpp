// This file is part of Shingo, a native Signal client.
#include "history/history_jump_down.h"

#include "ui/effects/ripple_animation.h"
#include "ui/painter.h"
#include "window/window_theme.h"
#include "styles/palette.h"
#include "styles/style_history.h"

namespace History {

JumpDownButton::JumpDownButton(QWidget *parent)
: RippleButton(parent, st::historyToDownRipple)
, _shadow(st::historyComposeShadow) {
	const auto extend = _shadow.extend();
	resize(
		extend.left() + st::historyToDownSize + extend.right(),
		card().y() + st::historyToDownSize + extend.bottom());
	setCursor(style::cur_pointer);
	setAccessibleName(u"Go to the newest messages"_q);
	hide();
}

QRect JumpDownButton::card() const {
	const auto extend = _shadow.extend();
	return QRect(
		extend.left(),
		// Its number is half over it.
		std::max(extend.top(), st::historyToDownBadgeSize / 2),
		st::historyToDownSize,
		st::historyToDownSize);
}

void JumpDownButton::setUnreadCount(int count) {
	if (_unreadCount != count) {
		_unreadCount = count;
		update();
	}
}

QImage JumpDownButton::prepareRippleMask() const {
	return Ui::RippleAnimation::EllipseMask(card().size());
}

QPoint JumpDownButton::prepareRippleStartPosition() const {
	return mapFromGlobal(QCursor::pos()) - card().topLeft();
}

void JumpDownButton::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	const auto card = this->card();
	const auto radius = card.height() / 2;
	const auto over = isOver() || isDown();
	_shadow.paint(p, card, radius);
	Window::Theme::FillRoundedPanel(
		p,
		this,
		card,
		radius,
		st::historyComposeAreaBg);
	if (over) {
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::historyToDownBgOver);
		p.drawEllipse(card);
	}
	paintRipple(p, card.topLeft());
	Window::Theme::PaintCardOutline(p, card, radius);
	const auto &arrow = over
		? st::historyToDownArrowOver
		: st::historyToDownArrow;
	arrow.paintInCenter(p, card);
	if (_unreadCount <= 0) {
		return;
	}

	const auto text = QString::number(_unreadCount);
	const auto size = st::historyToDownBadgeSize;
	const auto badgeWidth = std::max(
		(st::historyToDownBadgeFont->width(text)
			+ 2 * st::historyToDownBadgePadding),
		size);
	const auto badge = QRect(
		card.x() + (card.width() - badgeWidth) / 2,
		card.y() - size / 2,
		badgeWidth,
		size);
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::dialogsUnreadBg);
		p.drawRoundedRect(badge, size / 2., size / 2.);
	}
	p.setFont(st::historyToDownBadgeFont);
	p.setPen(st::dialogsUnreadFg);
	p.drawText(badge, text, QTextOption(Qt::AlignCenter));
}

} // namespace History
