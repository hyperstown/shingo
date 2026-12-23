// This file is part of Shingo, a native Signal client.
#include "window/window_chat_columns.h"

#include "history/history_widget.h"
#include "info/info_panel.h"
#include "ui/layers/box_content.h"
#include "ui/qt_object_factory.h"
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_history.h"
#include "styles/style_info.h"

namespace Window {

ChatColumns::ChatColumns(
	QWidget *parent,
	not_null<Data::Session*> session,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox,
	bool infoShown)
: RpWidget(parent)
, _history(Ui::CreateChild<History::Widget>(this, session, showBox))
, _info(Ui::CreateChild<Info::Panel>(this, session, showBox))
, _infoShown(infoShown) {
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
	_info->mediaOpenRequests(
	) | rpl::on_next([=](Data::MediaGallery gallery) {
		_history->showMedia(std::move(gallery));
	}, lifetime());
	_info->chatColorRequests(
	) | rpl::on_next([=] {
		_history->showChooseTheme();
	}, lifetime());
	_info->deleteChatRequests(
	) | rpl::on_next([=] {
		_history->confirmDeleteChat();
	}, lifetime());
	sizeValue(
	) | rpl::on_next([=] {
		updateGeometry();
	}, lifetime());
}

not_null<History::Widget*> ChatColumns::history() const {
	return _history;
}

const QString &ChatColumns::conversationId() const {
	return _history->conversationId();
}

rpl::producer<QString> ChatColumns::chatRequests() const {
	return rpl::merge(_info->chatRequests(), _history->chatRequests());
}

rpl::producer<bool> ChatColumns::infoShownChanges() const {
	return _infoShownChanges.events();
}

void ChatColumns::setTitleControlsSpace(TitleControlsSpace space) {
	if (_titleControls != space) {
		_titleControls = space;
		updateGeometry();
	}
}

void ChatColumns::showConversation(const QString &id) {
	// Where the info covers the chat, a chosen chat comes to the front.
	if (_infoShown && !infoFits() && id != _history->conversationId()) {
		_infoShown = false;
		_history->setInfoShown(false);
	}
	_history->showConversation(id);
	_info->showConversation(id);
	updateGeometry();
}

void ChatColumns::toggleInfo() {
	_infoShown = !_infoShown;
	_history->setInfoShown(_infoShown);
	_infoShownChanges.fire_copy(_infoShown);
	updateGeometry();
}

bool ChatColumns::infoFits() const {
	const auto &margins = st::infoFloatingMargins;
	return (width() >= st::infoHistoryMinWidth
		+ st::infoWidth
		+ margins.left()
		+ margins.right());
}

void ChatColumns::updateGeometry() {
	const auto size = this->size();
	const auto info = _infoShown && !_history->conversationId().isEmpty();
	const auto columns = info && infoFits();
	_info->setVisible(info);
	_history->setVisible(!info || columns);
	_history->setGeometry(QRect(QPoint(), size));
	// Next to the chat the info floats on a card under the chat's header,
	// which goes on over it to the window's edge with the window's
	// buttons; over the chat it takes all its place, header and buttons.
	_info->setFloating(columns);
	_info->setCoversChat(info && !columns);
	_history->setTitleControlsSkip(_titleControls.left, _titleControls.right);
	_info->setTitleControlsSkip((info && !columns) ? _titleControls.right : 0);
	if (!columns) {
		_history->setInsets(0, 0);
		if (info) {
			_info->setGeometry(QRect(QPoint(), size));
		}
		return;
	}
	const auto &margins = st::infoFloatingMargins;
	const auto top = st::historyTopBarHeight + margins.top();
	const auto card = QRect(
		size.width() - margins.right() - st::infoWidth,
		top,
		st::infoWidth,
		size.height() - top - margins.bottom());
	_history->setInsets(0, size.width() - card.x() - margins.left());
	_info->setGeometry(card.marginsAdded(_info->shadowExtend()));
	_info->raise();
}

} // namespace Window
