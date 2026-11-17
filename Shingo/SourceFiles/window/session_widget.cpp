// This file is part of Shingo, a native Signal client.
#include "window/session_widget.h"

#include "calls/calls_call.h"
#include "calls/calls_group_call.h"
#include "calls/calls_instance.h"
#include "calls/calls_link_box.h"
#include "calls/calls_top_bar.h"
#include "chat_helpers/spelling.h"
#include "core/core_service.h"
#include "core/integrations.h"
#include "data/data_session.h"
#include "dialogs/dialogs_widget.h"
#include "history/history_widget.h"
#include "info/info_group_link_box.h"
#include "ui/layers/generic_box.h"
#include "media/media_player.h"
#include "core/settings.h"
#include "window/window_chat.h"
#include "window/window_chat_columns.h"
#include "window/window_notifications.h"
#include "window/window_theme.h"
#include "window/window_tray.h"
#include "ui/layers/box_content.h"
#include "ui/qt_object_factory.h"
#include "ui/toast/toast.h"
#include <QtGui/QShortcut>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_dialogs.h"
#include "styles/style_info.h"
#include "styles/style_calls.h"

namespace Window {
namespace {

// The app's own, set in main.cpp.
[[nodiscard]] Core::UiIntegration &UrlIntegration() {
	return static_cast<Core::UiIntegration&>(Ui::Integration::Instance());
}

} // namespace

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
, _dialogsShadow(Theme::CreateEdgeShadow(
	this,
	Theme::EdgeShadowSide::Right)) {
	Spelling::Start();
	_dialogsShadow->raise();
	MarkTitleArea(this, TitleArea::Full);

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

	rpl::merge(
		service->groupCreated(),
		service->groupJoined()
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
	_session->setCallLinkNames(crl::guard(this, [=](
			const QString &url,
			Fn<void(std::optional<QString> name)> done) {
		_calls->readCallLinkName(url, std::move(done));
	}));
	// Signal's call and group links clicked in chats open here, not in
	// the browser.
	UrlIntegration().setUrlHandler([=](const QString &url) {
		if (url.startsWith(u"https://signal.group/#"_q)) {
			showBox(Box(
				Info::JoinGroupBox,
				_session.get(),
				url,
				crl::guard(this, [=](const QString &id) {
					showConversation(id);
				})));
			return true;
		} else if (!Calls::Instance::IsCallLinkUrl(url)) {
			return false;
		}
		Calls::OpenCallLink(
			_session.get(),
			_calls.get(),
			url,
			crl::guard(this, [=](object_ptr<Ui::BoxContent> box) {
				showBox(std::move(box));
			}),
			crl::guard(this, [=](const QString &text) {
				Ui::Toast::Show(window(), text);
			}));
		return true;
	});
	history->callRequests(
	) | rpl::on_next([=](bool video) {
		_calls->startCall(history->conversationId(), video);
	}, lifetime());
	rpl::merge(
		_calls->currentValue() | rpl::to_empty,
		_calls->currentGroupValue() | rpl::to_empty
	) | rpl::on_next([=] {
		refreshCallBar();
		refreshGroupCallBar();
	}, lifetime());
	// A call stops what plays.
	rpl::merge(
		_calls->currentValue() | rpl::map(rpl::mappers::_1 != nullptr),
		_calls->currentGroupValue() | rpl::map(rpl::mappers::_1 != nullptr)
	) | rpl::filter(rpl::mappers::_1) | rpl::on_next([=] {
		_session->audio().pause();
	}, lifetime());
	_calls->peekUpdates(
	) | rpl::filter([=](const QString &id) {
		return (id == history->conversationId());
	}) | rpl::on_next([=] {
		refreshGroupCallBar();
	}, lifetime());

	sizeValue(
	) | rpl::on_next([=] {
		updateGeometry();
	}, lifetime());
}

void SessionWidget::refreshCallBar() {
	_callBar = nullptr;
	if (const auto call = _calls->current()) {
		_callBar = base::make_unique_q<Calls::TopBar>(
			this,
			_session.get(),
			call);
		const auto bar = _callBar.get();
		// Like Telegram, once the call is on, not while it rings here.
		call->stateValue(
		) | rpl::on_next([=](Calls::Call::State state) {
			using State = Calls::Call::State;
			const auto ringing = call->incoming()
				&& (state == State::Starting || state == State::Ringing);
			bar->setVisible(!ringing && state != State::Ended);
			updateGeometry();
		}, bar->lifetime());
	} else if (const auto group = _calls->currentGroup()) {
		_callBar = base::make_unique_q<Calls::TopBar>(
			this,
			_session.get(),
			group);
		const auto bar = _callBar.get();
		group->stateValue(
		) | rpl::on_next([=](Calls::GroupCall::State state) {
			using State = Calls::GroupCall::State;
			bar->setVisible(state != State::Ringing && state != State::Ended);
			updateGeometry();
			refreshGroupCallBar();
		}, bar->lifetime());
	}
	if (const auto bar = _callBar.get()) {
		bar->panelRequests(
		) | rpl::on_next([=] {
			_calls->showPanel();
		}, bar->lifetime());
	}
	updateGeometry();
}

void SessionWidget::refreshGroupCallBar() {
	const auto history = _chat->history();
	const auto &id = history->conversationId();
	const auto group = _calls->currentGroup();
	const auto inIt = group
		&& group->conversationId() == id
		&& group->state() != Calls::GroupCall::State::Ringing;
	history->setGroupCall(inIt ? 0 : _calls->peekCount(id));
}

void SessionWidget::updateGeometry() {
	const auto size = this->size();
	const auto left = std::min(st::dialogsWidth, size.width() / 2);
	const auto top = (_callBar && !_callBar->isHidden())
		? st::callBarHeight
		: 0;
	if (_callBar) {
		_callBar->setGeometry(0, 0, size.width(), st::callBarHeight);
	}
	const auto height = size.height() - top;
	_dialogs->setGeometry(0, top, left, height);
	_chat->setGeometry(left, top, size.width() - left, height);
	_dialogsShadow->setGeometry(
		left,
		top,
		Theme::EdgeShadowExtent(Theme::EdgeShadowSide::Right),
		height);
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

SessionWidget::~SessionWidget() {
	UrlIntegration().setUrlHandler(nullptr);
}

not_null<Data::Session*> SessionWidget::session() const {
	return _session.get();
}

rpl::producer<> SessionWidget::mainMenuRequests() const {
	return _mainMenuRequests.events();
}

rpl::producer<int> SessionWidget::unreadCountValue() const {
	return _session->unreadCountValue();
}

not_null<Calls::Instance*> SessionWidget::calls() const {
	return _calls.get();
}

void SessionWidget::setTitleControlsSpace(TitleControlsSpace space) {
	_dialogs->setTitleControlsSkip(space.left);
	// The chat list's card is on the left.
	_chat->setTitleControlsSpace({ .right = space.right });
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
	// Like Signal-Desktop, opening a group looks whether its call is on.
	if (id.startsWith(u"group:"_q)) {
		_calls->peek(id);
	}
	refreshGroupCallBar();
}

} // namespace Window
