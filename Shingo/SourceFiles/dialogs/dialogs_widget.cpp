// This file is part of Shingo, a native Signal client.
#include "dialogs/dialogs_widget.h"

#include "base/event_filter.h"
#include "core/core_service.h"
#include "data/data_session.h"
#include "dialogs/dialogs_list.h"
#include "dialogs/dialogs_notice.h"
#include "intro/intro_link.h"
#include "window/window_theme.h"
#include "window/window_title.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/scroll_area.h"
#include "ui/effects/radial_animation.h"
#include "ui/layers/generic_box.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/userpic.h"
#include <QtGui/QDesktopServices>
#include <QtWidgets/QTextEdit>
#include "styles/palette.h"
#include "styles/style_dialogs.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

namespace Dialogs {
namespace {

const auto kLatestRelease
	= u"https://github.com/hyperstown/shingo/releases/latest"_q;

[[nodiscard]] QString ConnectionStatusText(
		Data::ConnectionState state,
		int messages) {
	using State = Data::ConnectionState;
	switch (state) {
	case State::Offline: return u"Waiting for network…"_q;
	case State::Connecting: return u"Connecting…"_q;
	case State::Updating: return !messages
		? u"Updating…"_q
		: (messages == 1)
		? u"Updating… 1 new message"_q
		: u"Updating… %1 new messages"_q.arg(QLocale().toString(messages));
	case State::Online:
	case State::Unlinked:
	case State::Expired: return QString();
	}
	Unexpected("State in ConnectionStatusText.");
}

} // namespace

Widget::Widget(
	QWidget *parent,
	not_null<Data::Session*> session,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox)
: RpWidget(parent)
, _session(session)
, _showBox(std::move(showBox))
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
	st::dialogsEmpty))
, _searchIn(Ui::CreateChild<Ui::RpWidget>(this)) {
	paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = QPainter(this);
		Window::Theme::FillPanel(p, this, clip, st::dialogsBg);
	}, lifetime());
	Window::MarkTitleArea(this, Window::TitleArea::Full);
	setupHeader();
	setupSearchIn();
	setupList();
	setupConnectionState();
	setupNotice();
	showArchive(false);
}

Widget::~Widget() = default;

void Widget::setupHeader() {
	_menu->setClickedCallback([=] {
		_mainMenuRequests.fire({});
	});
	_back->setClickedCallback([=] {
		showArchive(false);
	});
	_cancelSearch->hide(anim::type::instant);
	_cancelSearch->setClickedCallback([=] {
		cancelSearchStep();
	});
	_search->changes(
	) | rpl::on_next([=] {
		updateCancelSearch();
		_list->setQuery(_search->getLastText());
		updateEmpty();
	}, _search->lifetime());
	_search->cancelled(
	) | rpl::on_next([=] {
		cancelSearchStep();
	}, _search->lifetime());
	_search->submits(
	) | rpl::on_next([=] {
		_list->chooseSelected();
	}, _search->lifetime());
	base::install_event_filter(_search->rawTextEdit(), [=](
			not_null<QEvent*> e) {
		if (e->type() != QEvent::KeyPress) {
			return base::EventFilterResult::Continue;
		}
		const auto key = static_cast<QKeyEvent*>(e.get())->key();
		if (key == Qt::Key_Down || key == Qt::Key_Up) {
			_list->selectSkip((key == Qt::Key_Down) ? 1 : -1);
			return base::EventFilterResult::Cancel;
		}
		return base::EventFilterResult::Continue;
	});
	widthValue(
	) | rpl::on_next([=] {
		updateHeaderGeometry();
	}, lifetime());
}

void Widget::setTitleControlsSkip(int skip) {
	if (_titleControlsSkip != skip) {
		_titleControlsSkip = skip;
		updateHeaderGeometry();
	}
}

void Widget::updateHeaderGeometry() {
	const auto height = st::dialogsHeaderHeight;
	const auto button = _archive ? _back.get() : _menu.get();
	button->moveToLeft(
		_titleControlsSkip + st::dialogsMenuToggleLeft,
		(height - button->height()) / 2);
	const auto left = _titleControlsSkip
		+ st::dialogsMenuToggleLeft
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

void Widget::setupSearchIn() {
	const auto cancel = Ui::CreateChild<Ui::IconButton>(
		_searchIn.get(),
		st::dialogsCancelSearchInPeer);
	cancel->setClickedCallback([=] {
		cancelSearchInChat();
	});
	_searchIn->hide();
	_searchIn->resize(
		width(),
		st::dialogsSearchHeaderHeight
			+ st::dialogsSearchInHeight
			+ st::lineWidth);
	_searchIn->widthValue(
	) | rpl::on_next([=](int width) {
		cancel->moveToRight(
			0,
			st::dialogsSearchHeaderHeight
				+ (st::dialogsSearchInHeight - cancel->height()) / 2);
	}, cancel->lifetime());
	_searchIn->paintRequest(
	) | rpl::on_next([=] {
		auto p = Painter(_searchIn);
		const auto width = _searchIn->width();
		const auto header = st::dialogsSearchHeaderHeight;
		p.fillRect(0, 0, width, header, st::searchedBarBg);
		p.fillRect(
			0,
			header,
			width,
			_searchIn->height() - header,
			st::dialogsBg);
		p.setFont(st::normalFont);
		p.setPen(st::searchedBarFg);
		p.drawTextLeft(
			st::dialogsPadding.left(),
			st::dialogsSearchHeaderTop,
			width,
			u"Search in:"_q);

		const auto &id = _searchInChat.current();
		const auto size = st::dialogsSearchInPhotoSize;
		const auto photo = QRect(
			st::dialogsSearchInPhotoPadding,
			header + (st::dialogsSearchInHeight - size) / 2,
			size,
			size);
		const auto name = _session->name(id);
		if (_session->isSelf(id)) {
			Ui::PaintNotesUserpic(p, photo);
		} else {
			Ui::PaintUserpic(p, photo, _session->userpic(id, size), id, name);
		}
		const auto left = photo.x() + size + st::dialogsSearchInSkip;
		const auto available = width - left - cancel->width();
		p.setFont(st::semiboldFont);
		p.setPen(st::windowBoldFg);
		p.drawTextLeft(
			left,
			header + st::dialogsSearchInNameTop,
			width,
			st::semiboldFont->elided(name, std::max(available, 0)));
		p.fillRect(
			0,
			_searchIn->height() - st::lineWidth,
			width,
			st::lineWidth,
			st::shadowFg);
	}, _searchIn->lifetime());
	_session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return (conversation.id == _searchInChat.current());
	}) | rpl::on_next([=] {
		_searchIn->update();
	}, _searchIn->lifetime());
}

void Widget::setupList() {
	_scroll = Ui::CreateChild<Ui::ScrollArea>(this);
	_list = _scroll->setOwnedWidget(
		object_ptr<List>(_scroll, _session, _showBox)).data();
	_list->openInWindowRequests(
	) | rpl::start_to_stream(_openInWindowRequests, _list->lifetime());
	_list->chatDeleted(
	) | rpl::start_to_stream(_chatDeleted, _list->lifetime());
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
	_list->scrollToRequests(
	) | rpl::on_next([=](std::pair<int, int> range) {
		_scroll->scrollToY(range.first, range.second);
	}, _list->lifetime());

	_list->emptyValue(
	) | rpl::on_next([=] {
		updateEmpty();
	}, _empty->lifetime());

	sizeValue(
	) | rpl::on_next([=] {
		updateListGeometry();
	}, _scroll->lifetime());
}

void Widget::updateListGeometry() {
	const auto size = this->size();
	auto top = st::dialogsHeaderHeight;
	if (!_searchIn->isHidden()) {
		_searchIn->setGeometry(0, top, size.width(), _searchIn->height());
		top += _searchIn->height();
	}
	if (_notice) {
		_notice->resizeToWidth(size.width());
		_notice->moveToLeft(0, top);
		top += _notice->height();
	}
	_scroll->setGeometry(0, top, size.width(), size.height() - top);
	_list->resizeToWidth(size.width());
	_empty->resizeToWidth(std::min(size.width(), st::dialogsEmpty.minWidth));
	_empty->moveToLeft(
		(size.width() - _empty->width()) / 2,
		top + st::dialogsEmptyTop);
}

void Widget::setupConnectionState() {
	const auto state = Ui::CreateChild<Ui::RpWidget>(this);
	const auto label = Ui::CreateChild<Ui::FlatLabel>(
		state,
		QString(),
		st::dialogsConnecting);
	label->setAttribute(Qt::WA_TransparentForMouseEvents);
	// Spinning like Telegram Desktop's while it isn't connected.
	const auto &radialSt = st::dialogsConnectingRadial;
	const auto radial = state->lifetime().make_state<
		Ui::InfiniteRadialAnimation
	>([=] { state->update(); }, radialSt);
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
		radial->draw(
			p,
			QPoint(
				st::dialogsConnectingPadding.left(),
				(state->height() - radialSt.size.height()) / 2),
			state->width());
	}, state->lifetime());
	const auto service = _session->service();
	rpl::combine(
		sizeValue(),
		rpl::combine(
			service->connectionStateValue(),
			service->catchingUpValue()
		) | rpl::map(ConnectionStatusText)
	) | rpl::on_next([=](QSize size, const QString &text) {
		state->setVisible(!text.isEmpty());
		if (text.isEmpty()) {
			radial->stop(anim::type::instant);
		} else if (!radial->animating()) {
			radial->start();
		}
		label->setText(text);
		const auto &padding = st::dialogsConnectingPadding;
		const auto left = padding.left()
			+ radialSt.size.width()
			+ st::dialogsConnectingRadialSkip;
		label->moveToLeft(left, padding.top());
		state->resize(
			left + label->width() + padding.right(),
			padding.top() + label->height() + padding.bottom());
		const auto margin = st::dialogsConnectingMargin;
		state->moveToLeft(margin, size.height() - state->height() - margin);
		state->raise();
	}, state->lifetime());
}

void Widget::setupNotice() {
	const auto service = _session->service();
	service->connectionStateValue(
	) | rpl::on_next([=](Data::ConnectionState state) {
		using State = Data::ConnectionState;
		_notice = nullptr;
		if (state == State::Unlinked) {
			_notice = base::make_unique_q<Notice>(
				this,
				st::dialogsNoticeUnlinked,
				u"Unlinked"_q,
				u"Click to link Shingo to your phone again."_q);
			_notice->setClickedCallback([=] {
				_showBox(Box(Intro::RelinkBox, service));
			});
		} else if (state == State::Expired) {
			_notice = base::make_unique_q<Notice>(
				this,
				st::dialogsNoticeExpired,
				u"This version is too old"_q,
				u"Signal doesn't take it anymore. Click to get the latest "
					"one."_q);
			_notice->setClickedCallback([] {
				QDesktopServices::openUrl(QUrl(kLatestRelease));
			});
		}
		if (_notice) {
			_notice->show();
		}
		updateListGeometry();
	}, lifetime());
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
	_list->setArchive(shown);
	updateCancelSearch();
	updateHeaderGeometry();
	updateEmpty();
}

void Widget::focusSearch() {
	if (_archive) {
		showArchive(false);
	}
	_search->setFocus();
	_search->selectAll();
}

void Widget::searchInChat(const QString &id) {
	if (id.isEmpty()) {
		cancelSearchInChat();
		return;
	}
	if (_archive) {
		showArchive(false);
	}
	_searchInChat = id;
	_searchIn->show();
	_searchIn->update();
	_list->setSearchInChat(id);
	updateCancelSearch();
	updateListGeometry();
	updateEmpty();
	_search->setFocus();
	_search->selectAll();
}

void Widget::cancelSearchInChat() {
	if (_searchInChat.current().isEmpty()) {
		return;
	}
	_searchInChat = QString();
	_searchIn->hide();
	_list->setSearchInChat(QString());
	updateCancelSearch();
	updateListGeometry();
	updateEmpty();
}

rpl::producer<QString> Widget::searchInChatValue() const {
	return _searchInChat.value();
}

const QString &Widget::searchInChatId() const {
	return _searchInChat.current();
}

void Widget::cancelSearchStep() {
	if (_search->getLastText().isEmpty()) {
		cancelSearchInChat();
		return;
	}
	_search->clear();
	_list->setQuery(QString());
	updateCancelSearch();
	updateEmpty();
}

void Widget::clearSearch() {
	_search->clear();
	cancelSearchInChat();
	_list->setQuery(QString());
	updateCancelSearch();
	updateEmpty();
}

void Widget::updateCancelSearch() {
	const auto shown = !_archive
		&& (!_search->getLastText().isEmpty()
			|| !_searchInChat.current().isEmpty());
	_cancelSearch->toggle(shown, anim::type::normal);
}

void Widget::updateEmpty() {
	const auto inChat = !_searchInChat.current().isEmpty();
	const auto searching = !_search->getLastText().trimmed().isEmpty();
	_empty->setText(inChat
		? u"No messages found."_q
		: searching
		? u"No chats or messages found."_q
		: u"No chats yet.\nMessages you send or receive show up here."_q);
	_empty->setVisible(_list
		&& _list->empty()
		&& !_archive
		&& (searching || !inChat));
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

rpl::producer<QString> Widget::openInWindowRequests() const {
	return _openInWindowRequests.events();
}

rpl::producer<QString> Widget::chatDeleted() const {
	return _chatDeleted.events();
}

} // namespace Dialogs
