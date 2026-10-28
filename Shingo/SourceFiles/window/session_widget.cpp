// This file is part of Shingo, a native Signal client.
#include "window/session_widget.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "dialogs/dialogs_widget.h"
#include "history/history_widget.h"
#include "core/settings.h"
#include "info/info_panel.h"
#include "window/window_notifications.h"
#include "window/window_tray.h"
#include "ui/layers/box_content.h"
#include "ui/qt_object_factory.h"
#include <QtGui/QShortcut>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_dialogs.h"
#include "styles/style_info.h"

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
	showBox))
, _info(Ui::CreateChild<Info::Panel>(this, _session.get(), showBox))
, _separator(Ui::CreateChild<Ui::RpWidget>(this))
, _infoSeparator(Ui::CreateChild<Ui::RpWidget>(this))
, _infoShown(Core::InfoPanelSetting()) {
	for (const auto separator : { _separator, _infoSeparator }) {
		separator->paintRequest(
		) | rpl::on_next([=](QRect clip) {
			QPainter(separator).fillRect(clip, st::shadowFg);
		}, separator->lifetime());
	}
	_history->setInfoShown(_infoShown);
	_history->infoToggleRequests(
	) | rpl::on_next([=] {
		toggleInfo();
	}, lifetime());
	_history->profileRequests(
	) | rpl::on_next([=](const QString &id) {
		if (!_infoShown) {
			toggleInfo();
		}
		_info->showProfile(id);
	}, lifetime());
	_info->closeRequests(
	) | rpl::on_next([=] {
		toggleInfo();
	}, lifetime());
	_info->chatRequests(
	) | rpl::on_next([=](const QString &id) {
		showConversation(id);
	}, lifetime());
	_info->mediaOpenRequests(
	) | rpl::on_next([=](const Data::Attachment &attachment) {
		_history->showMedia(attachment);
	}, lifetime());

	_dialogs->mainMenuRequests(
	) | rpl::start_to_stream(_mainMenuRequests, _dialogs->lifetime());

	service->groupCreated(
	) | rpl::on_next([=](const QString &id) {
		showConversation(id);
	}, lifetime());
	_history->closeRequests(
	) | rpl::on_next([=] {
		showConversation(QString());
	}, lifetime());
	_history->searchRequests(
	) | rpl::on_next([=] {
		_dialogs->searchInChat(_history->conversationId());
	}, lifetime());
	_dialogs->searchInChatValue(
	) | rpl::on_next([=](const QString &id) {
		_history->setSearchInChat(id);
	}, lifetime());
	const auto find = new QShortcut(QKeySequence::Find, this);
	QObject::connect(find, &QShortcut::activated, [=] {
		const auto &id = _history->conversationId();
		if (id.isEmpty()) {
			_dialogs->focusSearch();
		} else {
			_dialogs->searchInChat(id);
		}
	});

	_dialogs->chosen(
	) | rpl::on_next([=](const QString &id) {
		showConversation(id);
	}, _dialogs->lifetime());
	_dialogs->messageChosen(
	) | rpl::on_next([=](const std::pair<QString, int64> &found) {
		// The next result of a search in this chat just scrolls to it.
		if (found.first != _history->conversationId()) {
			showConversation(found.first);
		}
		_history->showMessage(found.second);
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
	) | rpl::on_next([=] {
		updateGeometry();
	}, lifetime());
}

void SessionWidget::toggleInfo() {
	_infoShown = !_infoShown;
	Core::SetInfoPanelSetting(_infoShown);
	_history->setInfoShown(_infoShown);
	updateGeometry();
}

void SessionWidget::updateGeometry() {
	const auto size = this->size();
	const auto line = st::lineWidth;
	const auto left = std::min(st::dialogsWidth, size.width() / 2);
	_dialogs->setGeometry(0, 0, left, size.height());
	_separator->setGeometry(left, 0, line, size.height());

	const auto rest = size.width() - left - line;
	const auto info = _infoShown && !_history->conversationId().isEmpty();
	const auto columns = info && infoFits();
	_info->setVisible(info);
	_infoSeparator->setVisible(columns);
	_history->setVisible(!info || columns);
	if (!info) {
		_history->setGeometry(left + line, 0, rest, size.height());
	} else if (columns) {
		const auto history = rest - line - st::infoWidth;
		_history->setGeometry(left + line, 0, history, size.height());
		_infoSeparator->setGeometry(
			left + line + history,
			0,
			line,
			size.height());
		_info->setGeometry(
			size.width() - st::infoWidth,
			0,
			st::infoWidth,
			size.height());
	} else {
		_info->setGeometry(left + line, 0, rest, size.height());
	}
}

SessionWidget::~SessionWidget() = default;

not_null<Data::Session*> SessionWidget::session() const {
	return _session.get();
}

rpl::producer<> SessionWidget::mainMenuRequests() const {
	return _mainMenuRequests.events();
}

rpl::producer<int> SessionWidget::unreadCountValue() const {
	return _session->unreadCountValue();
}

void SessionWidget::showConversation(const QString &id) {
	// Where the info covers the chat, a chosen chat comes to the front.
	if (_infoShown && !infoFits() && id != _history->conversationId()) {
		_infoShown = false;
		_history->setInfoShown(false);
	}
	if (id != _dialogs->searchInChatId()) {
		_dialogs->cancelSearchInChat();
	}
	_dialogs->setActive(id);
	_history->showConversation(id);
	_info->showConversation(id);
	updateGeometry();
}

bool SessionWidget::infoFits() const {
	const auto left = std::min(st::dialogsWidth, width() / 2);
	const auto rest = width() - left - st::lineWidth;
	return (rest >= st::infoHistoryMinWidth + st::lineWidth + st::infoWidth);
}

} // namespace Window
