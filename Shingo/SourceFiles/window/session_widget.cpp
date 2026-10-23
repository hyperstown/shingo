// This file is part of Shingo, a native Signal client.
#include "window/session_widget.h"

#include "data/data_session.h"
#include "dialogs/dialogs_widget.h"
#include "history/history_widget.h"
#include "window/window_notifications.h"
#include "window/window_tray.h"
#include "ui/layers/box_content.h"
#include "ui/qt_object_factory.h"
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_dialogs.h"

namespace Window {

SessionWidget::SessionWidget(
	QWidget *parent,
	not_null<Core::Service*> service,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox)
: RpWidget(parent)
, _session(std::make_unique<Data::Session>(service))
, _dialogs(Ui::CreateChild<Dialogs::Widget>(this, _session.get()))
, _history(Ui::CreateChild<History::Widget>(
	this,
	_session.get(),
	std::move(showBox))) {
	const auto separator = Ui::CreateChild<Ui::RpWidget>(this);
	separator->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		QPainter(separator).fillRect(clip, st::shadowFg);
	}, separator->lifetime());

	_dialogs->mainMenuRequests(
	) | rpl::start_to_stream(_mainMenuRequests, _dialogs->lifetime());

	_dialogs->chosen(
	) | rpl::on_next([=](const QString &id) {
		showConversation(id);
	}, _dialogs->lifetime());

	_notifications = std::make_unique<Notifications>(_session.get(), [=] {
		const auto active = window()->isVisible() && window()->isActiveWindow();
		return active ? _history->conversationId() : QString();
	});
	_notifications->activations(
	) | rpl::on_next([=](const QString &id) {
		Activate(window());
		showConversation(id);
	}, lifetime());

	sizeValue(
	) | rpl::on_next([=](QSize size) {
		const auto left = std::min(st::dialogsWidth, size.width() / 2);
		_dialogs->setGeometry(0, 0, left, size.height());
		separator->setGeometry(left, 0, st::lineWidth, size.height());
		_history->setGeometry(
			left + st::lineWidth,
			0,
			size.width() - left - st::lineWidth,
			size.height());
	}, lifetime());
}

SessionWidget::~SessionWidget() = default;

rpl::producer<> SessionWidget::mainMenuRequests() const {
	return _mainMenuRequests.events();
}

rpl::producer<int> SessionWidget::unreadCountValue() const {
	return _session->unreadCountValue();
}

void SessionWidget::showConversation(const QString &id) {
	_dialogs->setActive(id);
	_history->showConversation(id);
}

} // namespace Window
