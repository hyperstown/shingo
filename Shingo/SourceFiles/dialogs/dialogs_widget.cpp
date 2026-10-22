// This file is part of Shingo, a native Signal client.
#include "dialogs/dialogs_widget.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "dialogs/dialogs_list.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/scroll_area.h"
#include "ui/qt_object_factory.h"
#include "styles/palette.h"
#include "styles/style_dialogs.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

namespace Dialogs {
namespace {

[[nodiscard]] QString ConnectionStatusText(Data::ConnectionState state) {
	using State = Data::ConnectionState;
	switch (state) {
	case State::Offline: return u"Waiting for network…"_q;
	case State::Connecting: return u"Connecting…"_q;
	case State::Updating: return u"Updating…"_q;
	case State::Online: return QString();
	}
	Unexpected("State in ConnectionStatusText.");
}

} // namespace

Widget::Widget(QWidget *parent, not_null<Data::Session*> session)
: RpWidget(parent)
, _session(session) {
	paintRequest(
	) | rpl::on_next([=](QRect clip) {
		QPainter(this).fillRect(clip, st::dialogsBg);
	}, lifetime());
	setupHeader();
	setupList();
}

void Widget::setupHeader() {
	const auto menu = Ui::CreateChild<Ui::IconButton>(
		this,
		st::mainMenuToggle);
	menu->setClickedCallback([=] {
		_mainMenuRequests.fire({});
	});
	const auto title = Ui::CreateChild<Ui::FlatLabel>(
		this,
		u"Chats"_q,
		st::dialogsHeaderTitle);
	const auto status = Ui::CreateChild<Ui::FlatLabel>(
		this,
		_session->service()->connectionStateValue(
		) | rpl::map(ConnectionStatusText),
		st::dialogsHeaderStatus);
	rpl::combine(
		widthValue(),
		title->sizeValue(),
		status->sizeValue()
	) | rpl::on_next([=](int width, QSize titleSize, QSize statusSize) {
		const auto &padding = st::dialogsHeaderPadding;
		const auto height = st::dialogsHeaderHeight;
		menu->moveToLeft(
			st::dialogsMenuToggleLeft,
			(height - menu->height()) / 2);
		const auto left = st::dialogsMenuToggleLeft
			+ menu->width()
			+ padding.left();
		title->moveToLeft(left, (height - titleSize.height()) / 2);
		status->moveToLeft(
			left + titleSize.width() + st::dialogsHeaderStatusSkip,
			(height - statusSize.height()) / 2);
	}, title->lifetime());
}

void Widget::setupList() {
	const auto scroll = Ui::CreateChild<Ui::ScrollArea>(this);
	_list = scroll->setOwnedWidget(
		object_ptr<List>(scroll, _session)).data();

	const auto empty = Ui::CreateChild<Ui::FlatLabel>(
		this,
		u"No chats yet.\nMessages you send or receive show up here."_q,
		st::dialogsEmpty);
	_session->conversationsChanged(
	) | rpl::map([=] {
		return _session->conversations().empty();
	}) | rpl::on_next([=](bool isEmpty) {
		empty->setVisible(isEmpty);
	}, empty->lifetime());
	empty->setVisible(_session->conversations().empty());

	sizeValue(
	) | rpl::on_next([=](QSize size) {
		const auto top = st::dialogsHeaderHeight;
		scroll->setGeometry(0, top, size.width(), size.height() - top);
		_list->resizeToWidth(size.width());
		empty->resizeToWidth(std::min(size.width(), st::dialogsEmpty.minWidth));
		empty->moveToLeft(
			(size.width() - empty->width()) / 2,
			top + st::dialogsEmptyTop);
	}, scroll->lifetime());
}

void Widget::setActive(const QString &id) {
	_list->setActive(id);
}

rpl::producer<QString> Widget::chosen() const {
	return _list->chosen();
}

rpl::producer<> Widget::mainMenuRequests() const {
	return _mainMenuRequests.events();
}

} // namespace Dialogs
