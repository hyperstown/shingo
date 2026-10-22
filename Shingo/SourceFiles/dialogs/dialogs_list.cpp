// This file is part of Shingo, a native Signal client.
#include "dialogs/dialogs_list.h"

#include "data/data_session.h"
#include "ui/format.h"
#include "ui/painter.h"
#include "ui/userpic.h"
#include "styles/palette.h"
#include "styles/style_dialogs.h"
#include "styles/style_widgets.h"

namespace Dialogs {

List::List(QWidget *parent, not_null<Data::Session*> session)
: RpWidget(parent)
, _session(session) {
	setMouseTracking(true);
	_session->conversationsChanged(
	) | rpl::on_next([=] {
		rebuild();
	}, lifetime());
	rebuild();
}

void List::setActive(const QString &id) {
	if (_active == id) {
		return;
	}
	_active = id;
	update();
}

rpl::producer<QString> List::chosen() const {
	return _chosen.events();
}

void List::rebuild() {
	const auto &conversations = _session->conversations();
	_rows.clear();
	_rows.reserve(conversations.size());
	for (const auto &conversation : conversations) {
		auto row = Row{
			.id = conversation.id,
			.date = conversation.lastActivity
				? Ui::FormatDialogDate(conversation.lastActivity)
				: QString(),
			.unread = conversation.unread,
		};
		row.name.setText(st::semiboldTextStyle, conversation.title);
		row.preview.setText(
			st::defaultTextStyle,
			conversation.preview.simplified());
		_rows.push_back(std::move(row));
	}
	_over = _pressed = -1;
	resizeToWidth(width());
	update();
}

int List::resizeGetHeight(int newWidth) {
	return int(_rows.size()) * st::dialogsRowHeight;
}

void List::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto clip = e->rect();
	p.fillRect(clip, st::dialogsBg);
	const auto from = std::max(clip.top() / st::dialogsRowHeight, 0);
	const auto till = std::min(
		(clip.bottom() / st::dialogsRowHeight) + 1,
		int(_rows.size()));
	for (auto i = from; i < till; ++i) {
		const auto &row = _rows[i];
		paintRow(
			p,
			row,
			i * st::dialogsRowHeight,
			(i == _over),
			(row.id == _active));
	}
}

void List::paintRow(
		Painter &p,
		const Row &row,
		int top,
		bool over,
		bool active) {
	const auto full = QRect(0, top, width(), st::dialogsRowHeight);
	if (active) {
		p.fillRect(full, st::dialogsBgActive);
	} else if (over) {
		p.fillRect(full, st::dialogsBgOver);
	}
	const auto &padding = st::dialogsPadding;
	Ui::PaintInitialsUserpic(
		p,
		QRect(
			padding.left(),
			top + padding.top(),
			st::dialogsPhotoSize,
			st::dialogsPhotoSize),
		row.id,
		row.name.toString());

	const auto left = st::dialogsNameLeft;
	const auto right = width() - padding.right();

	auto dateWidth = 0;
	if (!row.date.isEmpty()) {
		dateWidth = st::dialogsDateFont->width(row.date);
		p.setFont(st::dialogsDateFont);
		p.setPen(active
			? st::dialogsDateFgActive
			: over
			? st::dialogsDateFgOver
			: st::dialogsDateFg);
		p.drawTextLeft(
			right - dateWidth,
			top + st::dialogsNameTop,
			width(),
			row.date);
	}
	p.setPen(active
		? st::dialogsNameFgActive
		: over
		? st::dialogsNameFgOver
		: st::dialogsNameFg);
	row.name.drawLeftElided(
		p,
		left,
		top + st::dialogsNameTop,
		std::max(right - left - dateWidth - st::dialogsDateSkip, 0),
		width());

	auto previewRight = right;
	if (row.unread > 0) {
		const auto text = QString::number(row.unread);
		const auto height = st::dialogsUnreadHeight;
		const auto textWidth = st::dialogsUnreadFont->width(text);
		const auto badgeWidth = std::max(
			textWidth + 2 * st::dialogsUnreadPadding,
			height);
		const auto badge = QRect(
			right - badgeWidth,
			top + st::dialogsUnreadTop,
			badgeWidth,
			height);
		{
			auto hq = PainterHighQualityEnabler(p);
			p.setPen(Qt::NoPen);
			p.setBrush(active ? st::dialogsUnreadBgActive : st::dialogsUnreadBg);
			p.drawRoundedRect(badge, height / 2., height / 2.);
		}
		p.setFont(st::dialogsUnreadFont);
		p.setPen(active ? st::dialogsUnreadFgActive : st::dialogsUnreadFg);
		p.drawText(badge, text, QTextOption(Qt::AlignCenter));
		previewRight -= badgeWidth + st::dialogsDateSkip;
	}
	p.setPen(active
		? st::dialogsTextFgActive
		: over
		? st::dialogsTextFgOver
		: st::dialogsTextFg);
	row.preview.drawLeftElided(
		p,
		left,
		top + st::dialogsTextTop,
		std::max(previewRight - left, 0),
		width());
}

int List::rowAt(QPoint position) const {
	if (position.y() < 0 || !rect().contains(position)) {
		return -1;
	}
	const auto index = position.y() / st::dialogsRowHeight;
	return (index < int(_rows.size())) ? index : -1;
}

void List::updateRow(int index) {
	if (index >= 0) {
		update(0, index * st::dialogsRowHeight, width(), st::dialogsRowHeight);
	}
}

void List::updateOver(QPoint position) {
	const auto over = rowAt(position);
	if (_over != over) {
		updateRow(_over);
		_over = over;
		updateRow(_over);
		setCursor((_over >= 0) ? style::cur_pointer : style::cur_default);
	}
}

void List::mouseMoveEvent(QMouseEvent *e) {
	updateOver(e->pos());
}

void List::mousePressEvent(QMouseEvent *e) {
	updateOver(e->pos());
	if (e->button() == Qt::LeftButton) {
		_pressed = _over;
	}
}

void List::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, -1);
	updateOver(e->pos());
	if (pressed >= 0 && pressed == _over && e->button() == Qt::LeftButton) {
		_chosen.fire_copy(_rows[pressed].id);
	}
}

void List::leaveEventHook(QEvent *e) {
	updateOver(QPoint(-1, -1));
}

} // namespace Dialogs
