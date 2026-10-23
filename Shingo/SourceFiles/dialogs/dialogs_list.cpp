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
namespace {

[[nodiscard]] QString FirstName(const QString &name) {
	const auto words = name.split(' ', Qt::SkipEmptyParts);
	return words.isEmpty() ? name : words.front();
}

} // namespace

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
		if (!conversation.lastActivity) {
			continue;
		}
		auto row = Row{
			.id = conversation.id,
			.group = conversation.group,
			.self = _session->isSelf(conversation.id),
			.media = conversation.previewMedia,
			.date = Ui::FormatDialogDate(conversation.lastActivity),
			.unread = conversation.unread,
			.muted = conversation.muted,
		};
		if (conversation.group && !conversation.previewAuthor.isEmpty()) {
			const auto &author = conversation.previewAuthor;
			row.author = (_session->isSelf(author)
				? u"You"_q
				: FirstName(_session->name(author))) + ':';
		}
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
	const auto photo = QRect(
		padding.left(),
		top + padding.top(),
		st::dialogsPhotoSize,
		st::dialogsPhotoSize);
	if (row.self) {
		Ui::PaintNotesUserpic(p, photo);
	} else {
		Ui::PaintUserpic(
			p,
			photo,
			_session->userpic(row.id, st::dialogsPhotoSize),
			row.id,
			row.name.toString());
	}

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
	auto nameLeft = left;
	if (row.group) {
		const auto &icon = active
			? st::dialogsChatIcon.active
			: over
			? st::dialogsChatIcon.over
			: st::dialogsChatIcon.icon;
		icon.paint(p, nameLeft, top + st::dialogsNameTop, width());
		nameLeft += icon.width() + st::dialogsChatTypeSkip;
	}
	p.setPen(active
		? st::dialogsNameFgActive
		: over
		? st::dialogsNameFgOver
		: st::dialogsNameFg);
	row.name.drawLeftElided(
		p,
		nameLeft,
		top + st::dialogsNameTop,
		std::max(right - nameLeft - dateWidth - st::dialogsDateSkip, 0),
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
			p.setBrush(active
				? (row.muted
					? st::dialogsUnreadBgMutedActive
					: st::dialogsUnreadBgActive)
				: row.muted
				? st::dialogsUnreadBgMuted
				: st::dialogsUnreadBg);
			p.drawRoundedRect(badge, height / 2., height / 2.);
		}
		p.setFont(st::dialogsUnreadFont);
		p.setPen(active ? st::dialogsUnreadFgActive : st::dialogsUnreadFg);
		p.drawText(badge, text, QTextOption(Qt::AlignCenter));
		previewRight -= badgeWidth + st::dialogsDateSkip;
	}
	auto previewLeft = left;
	const auto paintService = [&](const QString &text) {
		const auto &font = st::dialogsTextFont;
		const auto elided = font->elided(
			text,
			std::max(previewRight - previewLeft, 0));
		p.setFont(font);
		p.setPen(active
			? st::dialogsTextFgServiceActive
			: over
			? st::dialogsTextFgServiceOver
			: st::dialogsTextFgService);
		p.drawTextLeft(previewLeft, top + st::dialogsTextTop, width(), elided);
		previewLeft += font->width(elided) + font->spacew;
	};
	if (!row.author.isEmpty()) {
		paintService(row.author);
	}
	if (!row.media.isEmpty()) {
		paintService(row.preview.isEmpty() ? row.media : (row.media + ','));
	}
	p.setPen(active
		? st::dialogsTextFgActive
		: over
		? st::dialogsTextFgOver
		: st::dialogsTextFg);
	row.preview.drawLeftElided(
		p,
		previewLeft,
		top + st::dialogsTextTop,
		std::max(previewRight - previewLeft, 0),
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
