// This file is part of Shingo, a native Signal client.
#include "info/info_peer_list.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "ui/painter.h"
#include "ui/pill_button.h"
#include "ui/userpic.h"
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_info.h"

namespace Info {

PeerList::PeerList(
	QWidget *parent,
	not_null<Data::Session*> session,
	std::vector<Data::GroupMember> rows)
: RpWidget(parent)
, _session(session)
, _rows(std::move(rows)) {
	setMouseTracking(true);
	_session->conversationsChanged(
	) | rpl::on_next([=] {
		update();
	}, lifetime());
}

void PeerList::setStatus(Fn<QString(const QString &id)> status) {
	_status = std::move(status);
	update();
}

rpl::producer<QString> PeerList::clicks() const {
	return _clicks.events();
}

auto PeerList::menuRequests() const -> rpl::producer<MenuRequest> {
	return _menuRequests.events();
}

int PeerList::resizeGetHeight(int newWidth) {
	return int(_rows.size()) * st::infoMemberHeight;
}

QString PeerList::status(const QString &id, const QString &name) const {
	const auto conversation = _session->conversation(id);
	if (_status) {
		return _status(id);
	} else if (!conversation) {
		return QString();
	} else if (conversation->group) {
		return (conversation->members == 1)
			? u"1 member"_q
			: u"%1 members"_q.arg(conversation->members);
	}
	return (!conversation->phone.isEmpty() && conversation->phone != name)
		? conversation->phone
		: QString();
}

void PeerList::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto height = st::infoMemberHeight;
	const auto from = std::max(e->rect().top() / height, 0);
	const auto till = std::min(
		e->rect().bottom() / height + 1,
		int(_rows.size()));
	for (auto i = from; i < till; ++i) {
		const auto &row = _rows[i];
		const auto top = i * height;
		const auto self = _session->isSelf(row.id);
		if (i == _selected && !self) {
			// A pill inside the chat info's card, like its other rows.
			Ui::PaintPill(
				p,
				QRect(0, top, width(), height),
				st::infoCardRowMargin,
				st::infoCardRowRadius,
				st::windowBgOver);
		}
		const auto name = self
			? u"You"_q
			: _session->name(row.id);
		const auto size = st::infoMemberPhotoSize;
		Ui::PaintUserpic(
			p,
			QRect(st::infoMemberPhotoPosition + QPoint(0, top), QSize(size, size)),
			_session->userpic(row.id, size),
			row.id,
			self ? _session->service()->selfProfile().name : name);

		const auto left = st::infoMemberNamePosition.x();
		auto available = width() - left - st::infoMemberRight;
		p.setFont(st::normalFont);
		p.setPen(st::windowSubTextFg);
		if (row.admin) {
			const auto label = u"admin"_q;
			p.drawTextRight(
				st::infoMemberRight,
				top + (height - st::normalFont->height) / 2,
				width(),
				label);
			available -= st::normalFont->width(label) + st::normalFont->spacew;
		}
		const auto status = this->status(row.id, name);
		p.drawTextLeft(
			left,
			top + st::infoMemberStatusPosition.y(),
			width(),
			st::normalFont->elided(status, available));
		const auto nameTop = status.isEmpty()
			? (height - st::semiboldFont->height) / 2
			: st::infoMemberNamePosition.y();
		p.setFont(st::semiboldFont);
		p.setPen(st::windowBoldFg);
		p.drawTextLeft(
			left,
			top + nameTop,
			width(),
			st::semiboldFont->elided(name, std::max(available, 0)));
	}
}

int PeerList::indexAt(QPoint position) const {
	const auto index = position.y() / st::infoMemberHeight;
	return (position.y() >= 0 && index < int(_rows.size()))
		? index
		: -1;
}

void PeerList::select(int index) {
	if (_selected == index) {
		return;
	}
	_selected = index;
	const auto clickable = (index >= 0)
		&& !_session->isSelf(_rows[index].id);
	setCursor(clickable ? style::cur_pointer : style::cur_default);
	update();
}

void PeerList::mouseMoveEvent(QMouseEvent *e) {
	select(indexAt(e->pos()));
}

void PeerList::mousePressEvent(QMouseEvent *e) {
	_pressed = (e->button() == Qt::LeftButton) ? indexAt(e->pos()) : -1;
}

void PeerList::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, -1);
	if (pressed >= 0
		&& pressed == indexAt(e->pos())
		&& !_session->isSelf(_rows[pressed].id)) {
		_clicks.fire_copy(_rows[pressed].id);
	}
}

void PeerList::contextMenuEvent(QContextMenuEvent *e) {
	const auto index = indexAt(e->pos());
	if (index >= 0 && !_session->isSelf(_rows[index].id)) {
		_menuRequests.fire({ _rows[index].id, e->globalPos() });
	}
}

void PeerList::leaveEventHook(QEvent *e) {
	select(-1);
}

} // namespace Info
