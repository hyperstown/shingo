// This file is part of Shingo, a native Signal client.
#include "window/window_chat_columns.h"

#include "history/history_widget.h"
#include "info/info_panel.h"
#include "ui/layers/box_content.h"
#include "ui/qt_object_factory.h"
#include "styles/palette.h"
#include "styles/style_basic.h"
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
, _separator(Ui::CreateChild<Ui::RpWidget>(this))
, _infoShown(infoShown) {
	_separator->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		QPainter(_separator).fillRect(clip, st::shadowFg);
	}, _separator->lifetime());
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
	return (width()
		>= st::infoHistoryMinWidth + st::lineWidth + st::infoWidth);
}

void ChatColumns::updateGeometry() {
	const auto size = this->size();
	const auto line = st::lineWidth;
	const auto info = _infoShown && !_history->conversationId().isEmpty();
	const auto columns = info && infoFits();
	_info->setVisible(info);
	_separator->setVisible(columns);
	_history->setVisible(!info || columns);
	if (!info) {
		_history->setGeometry(QRect(QPoint(), size));
	} else if (columns) {
		const auto history = size.width() - line - st::infoWidth;
		_history->setGeometry(0, 0, history, size.height());
		_separator->setGeometry(history, 0, line, size.height());
		_info->setGeometry(
			size.width() - st::infoWidth,
			0,
			st::infoWidth,
			size.height());
	} else {
		_info->setGeometry(QRect(QPoint(), size));
	}
}

} // namespace Window
