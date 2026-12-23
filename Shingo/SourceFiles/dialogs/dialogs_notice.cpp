// This file is part of Shingo, a native Signal client.
#include "dialogs/dialogs_notice.h"

#include "ui/effects/ripple_animation.h"
#include "ui/widgets/labels.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "window/window_theme.h"
#include "styles/palette.h"
#include "styles/style_dialogs.h"
#include "styles/style_widgets.h"

namespace Dialogs {

Notice::Notice(
	QWidget *parent,
	const style::icon &icon,
	const QString &title,
	const QString &text)
: RippleButton(parent, st::defaultRippleAnimationBgOver)
, _icon(icon)
, _title(Ui::CreateChild<Ui::FlatLabel>(this, title, st::dialogsNoticeTitle))
, _text(Ui::CreateChild<Ui::FlatLabel>(this, text, st::dialogsNoticeText)) {
	for (const auto label : { _title, _text }) {
		label->setAttribute(Qt::WA_TransparentForMouseEvents);
	}
}

QRect Notice::card() const {
	return rect().marginsRemoved(st::dialogsNoticeMargin);
}

int Notice::resizeGetHeight(int newWidth) {
	const auto &margin = st::dialogsNoticeMargin;
	const auto &padding = st::dialogsNoticePadding;
	const auto left = margin.left()
		+ padding.left()
		+ _icon.width()
		+ st::dialogsNoticeIconSkip;
	const auto inner = std::max(
		newWidth - left - padding.right() - margin.right(),
		1);
	_title->resizeToWidth(inner);
	_title->moveToLeft(left, margin.top() + padding.top(), newWidth);
	_text->resizeToWidth(inner);
	_text->moveToLeft(
		left,
		_title->y() + _title->height() + st::dialogsNoticeTextSkip,
		newWidth);
	return _text->y() + _text->height() + padding.bottom() + margin.bottom();
}

void Notice::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	const auto card = this->card();
	const auto radius = st::dialogsRowRadius;
	Window::Theme::FillRoundedPanel(
		p,
		this,
		card,
		radius,
		isOver() ? st::windowBgRipple : st::windowBgOver);
	paintRipple(p, card.topLeft());
	Window::Theme::PaintCardOutline(p, card, radius);
	_icon.paint(
		p,
		card.x() + st::dialogsNoticePadding.left(),
		card.y() + (card.height() - _icon.height()) / 2,
		width());
}

void Notice::onStateChanged(State was, StateChangeSource source) {
	RippleButton::onStateChanged(was, source);
	update();
}

QImage Notice::prepareRippleMask() const {
	return Ui::RippleAnimation::RoundRectMask(
		card().size(),
		st::dialogsRowRadius);
}

QPoint Notice::prepareRippleStartPosition() const {
	return mapFromGlobal(QCursor::pos()) - card().topLeft();
}

} // namespace Dialogs
