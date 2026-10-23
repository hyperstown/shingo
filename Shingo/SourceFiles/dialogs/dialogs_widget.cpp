// This file is part of Shingo, a native Signal client.
#include "dialogs/dialogs_widget.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "dialogs/dialogs_list.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/scroll_area.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "styles/palette.h"
#include "styles/style_dialogs.h"
#include "styles/style_layers.h"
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
, _session(session)
, _menu(Ui::CreateChild<Ui::IconButton>(this, st::mainMenuToggle))
, _back(Ui::CreateChild<Ui::IconButton>(this, st::dialogsBack))
, _archiveTitle(Ui::CreateChild<Ui::FlatLabel>(
	this,
	u"Archived chats"_q,
	st::dialogsHeaderTitle))
, _search(Ui::CreateChild<Ui::InputField>(
	this,
	st::dialogsFilter,
	rpl::single(u"Search"_q)))
, _cancelSearch(Ui::CreateChild<Ui::CrossButton>(
	this,
	st::dialogsCancelSearch))
, _empty(Ui::CreateChild<Ui::FlatLabel>(
	this,
	QString(),
	st::dialogsEmpty)) {
	paintRequest(
	) | rpl::on_next([=](QRect clip) {
		QPainter(this).fillRect(clip, st::dialogsBg);
	}, lifetime());
	setupHeader();
	setupList();
	setupConnectionState();
	showArchive(false);
}

void Widget::setupHeader() {
	_menu->setClickedCallback([=] {
		_mainMenuRequests.fire({});
	});
	_back->setClickedCallback([=] {
		showArchive(false);
	});
	_cancelSearch->hide(anim::type::instant);
	_cancelSearch->setClickedCallback([=] {
		clearSearch();
	});
	_search->changes(
	) | rpl::on_next([=] {
		const auto query = _search->getLastText();
		_cancelSearch->toggle(!query.isEmpty(), anim::type::normal);
		_list->setQuery(query);
		updateEmpty();
	}, _search->lifetime());
	_search->cancelled(
	) | rpl::on_next([=] {
		clearSearch();
	}, _search->lifetime());
	widthValue(
	) | rpl::on_next([=] {
		updateHeaderGeometry();
	}, lifetime());
}

void Widget::updateHeaderGeometry() {
	const auto height = st::dialogsHeaderHeight;
	const auto button = _archive ? _back.get() : _menu.get();
	button->moveToLeft(
		st::dialogsMenuToggleLeft,
		(height - button->height()) / 2);
	const auto left = st::dialogsMenuToggleLeft
		+ button->width()
		+ st::dialogsFilterSkip;
	const auto right = st::dialogsHeaderPadding.right();
	_search->resizeToWidth(std::max(width() - left - right, 1));
	_search->moveToLeft(left, (height - _search->height()) / 2);
	_cancelSearch->moveToLeft(
		left + _search->width() - _cancelSearch->width(),
		_search->y());
	_archiveTitle->moveToLeft(
		left + st::dialogsHeaderPadding.left(),
		(height - _archiveTitle->height()) / 2);
}

void Widget::setupList() {
	const auto scroll = Ui::CreateChild<Ui::ScrollArea>(this);
	_list = scroll->setOwnedWidget(
		object_ptr<List>(scroll, _session)).data();
	_list->archiveRequests(
	) | rpl::on_next([=] {
		showArchive(true);
	}, _list->lifetime());
	// A chat picked from the results takes the search away, like in
	// Telegram; a found message keeps it for the next one.
	_list->chosen(
	) | rpl::on_next([=] {
		if (!_search->getLastText().isEmpty()) {
			clearSearch();
		}
	}, _list->lifetime());

	_list->heightValue(
	) | rpl::on_next([=] {
		updateEmpty();
	}, _empty->lifetime());

	sizeValue(
	) | rpl::on_next([=](QSize size) {
		const auto top = st::dialogsHeaderHeight;
		scroll->setGeometry(0, top, size.width(), size.height() - top);
		_list->resizeToWidth(size.width());
		_empty->resizeToWidth(
			std::min(size.width(), st::dialogsEmpty.minWidth));
		_empty->moveToLeft(
			(size.width() - _empty->width()) / 2,
			top + st::dialogsEmptyTop);
	}, scroll->lifetime());
}

void Widget::setupConnectionState() {
	const auto state = Ui::CreateChild<Ui::RpWidget>(this);
	const auto label = Ui::CreateChild<Ui::FlatLabel>(
		state,
		QString(),
		st::dialogsConnecting);
	label->setAttribute(Qt::WA_TransparentForMouseEvents);
	state->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(state);
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(st::shadowFg);
		p.setBrush(st::boxBg);
		const auto radius = st::dialogsConnectingRadius;
		p.drawRoundedRect(
			QRectF(state->rect()).marginsRemoved({ 0.5, 0.5, 0.5, 0.5 }),
			radius,
			radius);
	}, state->lifetime());
	rpl::combine(
		sizeValue(),
		_session->service()->connectionStateValue(
		) | rpl::map(ConnectionStatusText)
	) | rpl::on_next([=](QSize size, const QString &text) {
		state->setVisible(!text.isEmpty());
		label->setText(text);
		const auto &padding = st::dialogsConnectingPadding;
		label->moveToLeft(padding.left(), padding.top());
		state->resize(
			padding.left() + label->width() + padding.right(),
			padding.top() + label->height() + padding.bottom());
		const auto margin = st::dialogsConnectingMargin;
		state->moveToLeft(margin, size.height() - state->height() - margin);
		state->raise();
	}, state->lifetime());
}

void Widget::showArchive(bool shown) {
	_archive = shown;
	if (shown) {
		clearSearch();
	}
	_menu->setVisible(!shown);
	_back->setVisible(shown);
	_archiveTitle->setVisible(shown);
	_search->setVisible(!shown);
	_cancelSearch->setVisible(!shown && !_search->getLastText().isEmpty());
	_list->setArchive(shown);
	updateHeaderGeometry();
	updateEmpty();
}

void Widget::clearSearch() {
	_search->clear();
	_cancelSearch->hide(anim::type::normal);
	_list->setQuery(QString());
	updateEmpty();
}

void Widget::updateEmpty() {
	const auto searching = !_search->getLastText().trimmed().isEmpty();
	_empty->setText(searching
		? u"No chats or messages found."_q
		: u"No chats yet.\nMessages you send or receive show up here."_q);
	_empty->setVisible(_list->empty() && !_archive);
}

void Widget::keyPressEvent(QKeyEvent *e) {
	if (e->key() == Qt::Key_Escape && _archive) {
		showArchive(false);
	} else {
		RpWidget::keyPressEvent(e);
	}
}

void Widget::setActive(const QString &id) {
	_list->setActive(id);
}

rpl::producer<QString> Widget::chosen() const {
	return _list->chosen();
}

auto Widget::messageChosen() const
-> rpl::producer<std::pair<QString, int64>> {
	return _list->messageChosen();
}

rpl::producer<> Widget::mainMenuRequests() const {
	return _mainMenuRequests.events();
}

} // namespace Dialogs
