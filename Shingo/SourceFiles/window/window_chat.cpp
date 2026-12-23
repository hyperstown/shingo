// This file is part of Shingo, a native Signal client.
#include "window/window_chat.h"

#include "core/flavor.h"
#include "data/data_session.h"
#include "history/history_widget.h"
#include "window/window_chat_columns.h"
#include "window/window_theme.h"
#include "window/window_title.h"
#include "ui/layers/box_content.h"
#include "ui/layers/layer_widget.h"
#include "ui/qt_object_factory.h"
#include "ui/ui_utility.h"
#include "styles/palette.h"
#include "styles/style_shingo.h"

namespace Window {

ChatWindow::ChatWindow(not_null<Data::Session*> session, const QString &id)
: _session(session)
, _title(std::make_unique<CardTitle>(this))
, _chat(Ui::CreateChild<ChatColumns>(
	body().get(),
	session,
	[=](object_ptr<Ui::BoxContent> box) { showBox(std::move(box)); },
	false)) {
	setMinimumSize(st::windowMinSize);
	resize(st::chatWindowSize);

	body()->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = QPainter(body());
		Theme::FillPanel(p, body(), clip, st::windowBg);
	}, body()->lifetime());
	body()->sizeValue(
	) | rpl::on_next([=](QSize size) {
		_chat->setGeometry(QRect(QPoint(), size));
	}, _chat->lifetime());
	_title->spaceValue(
	) | rpl::on_next([=](TitleControlsSpace space) {
		_chat->setTitleControlsSpace(space);
	}, _chat->lifetime());
	_title->raise();

	const auto history = _chat->history();
	history->setSearchAvailable(false);
	history->closeRequests(
	) | rpl::on_next([=] {
		close();
	}, lifetime());
	_chat->chatRequests(
	) | rpl::on_next([=](const QString &id) {
		showConversation(id);
	}, lifetime());
	_session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return (conversation.id == _id);
	}) | rpl::on_next([=] {
		updateTitle();
	}, lifetime());

	showConversation(id);
}

ChatWindow::~ChatWindow() = default;

const QString &ChatWindow::conversationId() const {
	return _id;
}

rpl::producer<> ChatWindow::closeRequests() const {
	return _closeRequests.events();
}

rpl::producer<bool> ChatWindow::callRequests() const {
	return _chat->history()->callRequests();
}

void ChatWindow::closeEvent(QCloseEvent *e) {
	RpWindow::closeEvent(e);
	if (e->isAccepted()) {
		_closeRequests.fire({});
	}
}

void ChatWindow::showConversation(const QString &id) {
	_id = id;
	_chat->showConversation(id);
	updateTitle();
}

void ChatWindow::updateTitle() {
	const auto conversation = _session->conversation(_id);
	setTitle(conversation ? conversation->title : Core::AppName());
}

void ChatWindow::showBox(object_ptr<Ui::BoxContent> box) {
	ensureLayerCreated();
	_layer->showBox(
		std::move(box),
		Ui::LayerOption::KeepOther,
		anim::type::normal);
}

void ChatWindow::ensureLayerCreated() {
	if (_layer) {
		return;
	}
	_focusBeforeLayer = focusWidget();
	_layer = base::make_unique_q<Ui::LayerStackWidget>(
		body(),
		[] { return Ui::ShowPtr(); });
	_layer->hideFinishEvents(
	) | rpl::filter([=] {
		return _layer != nullptr; // The last one is sent from destructor.
	}) | rpl::on_next([=] {
		const auto focused = Ui::InFocusChain(_layer.get());
		base::take(_layer) = nullptr;
		if (focused && _focusBeforeLayer) {
			_focusBeforeLayer->setFocus();
		}
	}, _layer->lifetime());
	body()->sizeValue(
	) | rpl::on_next([=](QSize size) {
		_layer->setGeometry(QRect(QPoint(), size));
	}, _layer->lifetime());
	_layer->show();
}

} // namespace Window
