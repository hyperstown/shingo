// This file is part of Shingo, a native Signal client.
#include "window/session_widget.h"

#include "calls/calls_call.h"
#include "calls/calls_instance.h"
#include "calls/calls_top_bar.h"
#include "chat_helpers/spelling.h"
#include "core/core_service.h"
#include "data/data_session.h"
#include "dialogs/dialogs_widget.h"
#include "history/history_widget.h"
#include "core/settings.h"
#include "window/window_chat.h"
#include "window/window_chat_columns.h"
#include "window/window_notifications.h"
#include "window/window_tray.h"
#include "ui/layers/box_content.h"
#include "ui/qt_object_factory.h"
#include <QtGui/QShortcut>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_dialogs.h"
#include "styles/style_info.h"
#include "styles/style_calls.h"

namespace Window {

SessionWidget::SessionWidget(
	QWidget *parent,
	not_null<Core::Service*> service,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox)
: RpWidget(parent)
, _session(std::make_unique<Data::Session>(service))
, _dialogs(Ui::CreateChild<Dialogs::Widget>(this, _session.get(), showBox))
, _chat(Ui::CreateChild<ChatColumns>(
	this,
	_session.get(),
	showBox,
	Core::InfoPanelSetting()))
, _separator(Ui::CreateChild<Ui::RpWidget>(this)) {
	Spelling::Start();
	_separator->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		QPainter(_separator).fillRect(clip, st::shadowFg);
	}, _separator->lifetime());
	const auto history = _chat->history();
	_chat->infoShownChanges(
	) | rpl::on_next([=](bool shown) {
		Core::SetInfoPanelSetting(shown);
	}, lifetime());
	_chat->chatRequests(
	) | rpl::on_next([=](const QString &id) {
		showConversation(id);
	}, lifetime());

	_dialogs->mainMenuRequests(
	) | rpl::start_to_stream(_mainMenuRequests, _dialogs->lifetime());
	_dialogs->openInWindowRequests(
	) | rpl::on_next([=](const QString &id) {
		openInWindow(id);
	}, lifetime());
	_dialogs->chatDeleted(
	) | rpl::on_next([=](const QString &id) {
		closeChat(id);
	}, lifetime());

	service->groupCreated(
	) | rpl::on_next([=](const QString &id) {
		showConversation(id);
	}, lifetime());
	history->closeRequests(
	) | rpl::on_next([=] {
		showConversation(QString());
	}, lifetime());
	history->searchRequests(
	) | rpl::on_next([=] {
		_dialogs->searchInChat(history->conversationId());
	}, lifetime());
	_dialogs->searchInChatValue(
	) | rpl::on_next([=](const QString &id) {
		history->setSearchInChat(id);
	}, lifetime());
	const auto find = new QShortcut(QKeySequence::Find, this);
	QObject::connect(find, &QShortcut::activated, [=] {
		const auto &id = history->conversationId();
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
		if (found.first != history->conversationId()) {
			showConversation(found.first);
		}
		history->showMessage(found.second);
	}, _dialogs->lifetime());

	_notifications = std::make_unique<Notifications>(_session.get(), [=] {
		return activeConversation();
	});
	_notifications->activations(
	) | rpl::on_next([=](const QString &id) {
		Activate(window());
		showConversation(id);
	}, lifetime());

	_calls = std::make_unique<Calls::Instance>(_session.get());
	history->callRequests(
	) | rpl::on_next([=](bool video) {
		_calls->startCall(history->conversationId(), video);
	}, lifetime());
	_calls->currentValue(
	) | rpl::on_next([=](Calls::Call *call) {
		_callBar = nullptr;
		if (call) {
			showCallBar(call);
		}
		updateGeometry();
	}, lifetime());

	sizeValue(
	) | rpl::on_next([=] {
		updateGeometry();
	}, lifetime());
}

void SessionWidget::showCallBar(not_null<Calls::Call*> call) {
	_callBar = base::make_unique_q<Calls::TopBar>(this, _session.get(), call);
	const auto bar = _callBar.get();
	bar->panelRequests(
	) | rpl::on_next([=] {
		_calls->showPanel();
	}, bar->lifetime());
	// Like Telegram, once the call is on, not while it rings here.
	call->stateValue(
	) | rpl::on_next([=](Calls::Call::State state) {
		using State = Calls::Call::State;
		const auto ringing = call->incoming()
			&& (state == State::Starting || state == State::Ringing);
		bar->setVisible(!ringing && state != State::Ended);
		updateGeometry();
	}, bar->lifetime());
}

void SessionWidget::updateGeometry() {
	const auto size = this->size();
	const auto line = st::lineWidth;
	const auto left = std::min(st::dialogsWidth, size.width() / 2);
	const auto top = (_callBar && !_callBar->isHidden())
		? st::callBarHeight
		: 0;
	if (_callBar) {
		_callBar->setGeometry(0, 0, size.width(), st::callBarHeight);
	}
	_dialogs->setGeometry(0, top, left, size.height() - top);
	_separator->setGeometry(left, top, line, size.height() - top);
	_chat->setGeometry(
		left + line,
		top,
		size.width() - left - line,
		size.height() - top);
}

QString SessionWidget::activeConversation() const {
	if (window()->isVisible() && window()->isActiveWindow()) {
		return _chat->conversationId();
	}
	for (const auto &chat : _windows) {
		if (chat->isActiveWindow()) {
			return chat->conversationId();
		}
	}
	return QString();
}

void SessionWidget::openInWindow(const QString &id) {
	const auto i = ranges::find(_windows, id, &ChatWindow::conversationId);
	if (i != end(_windows)) {
		Activate(i->get());
		return;
	}
	_windows.push_back(std::make_unique<ChatWindow>(_session.get(), id));
	const auto raw = _windows.back().get();
	raw->closeRequests(
	) | rpl::on_next([=] {
		// It may be closing from inside itself.
		crl::on_main(this, [=] {
			const auto i = ranges::find(
				_windows,
				raw,
				&std::unique_ptr<ChatWindow>::get);
			if (i != end(_windows)) {
				_windows.erase(i);
			}
		});
	}, raw->lifetime());
	raw->callRequests(
	) | rpl::on_next([=](bool video) {
		_calls->startCall(raw->conversationId(), video);
	}, raw->lifetime());
	raw->show();
	Activate(raw);
}

void SessionWidget::closeChat(const QString &id) {
	if (_chat->conversationId() == id) {
		showConversation(QString());
	}
	for (const auto &chat : _windows) {
		if (chat->conversationId() == id) {
			chat->close();
		}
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

void SessionWidget::startCall(const QString &id, bool video) {
	_calls->startCall(id, video);
}

void SessionWidget::showConversation(const QString &id) {
	if (id != _dialogs->searchInChatId()) {
		_dialogs->cancelSearchInChat();
	}
	_dialogs->setActive(id);
	_chat->showConversation(id);
}

} // namespace Window
