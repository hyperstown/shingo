// This file is part of Shingo, a native Signal client.
#include "dialogs/dialogs_list.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "history/history_chat_actions.h"
#include "window/window_theme.h"
#include "ui/widgets/menu/menu_add_action_callback.h"
#include "ui/widgets/menu/menu_add_action_callback_factory.h"
#include "ui/widgets/popup_menu.h"
#include "ui/format.h"
#include "ui/mute_menu.h"
#include "ui/painter.h"
#include "ui/typing_dots.h"
#include "ui/userpic.h"
#include "styles/palette.h"
#include "styles/style_dialogs.h"
#include "styles/style_history.h"
#include "styles/style_widgets.h"

namespace Dialogs {
namespace {

// Typing fast searches once, when the typing stops.
constexpr auto kSearchDelay = crl::time(300);

} // namespace

List::List(
	QWidget *parent,
	not_null<Data::Session*> session,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox)
: RpWidget(parent)
, _session(session)
, _showBox(std::move(showBox))
, _searchTimer([=] {
	_session->service()->searchMessages(_query, _searchInChat);
}) {
	setMouseTracking(true);
	_session->conversationsChanged(
	) | rpl::on_next([=] {
		rebuild();
	}, lifetime());
	_typingAnimation.init([=] {
		auto typing = false;
		for (auto i = 0, count = int(_rows.size()); i != count; ++i) {
			if (!typingText(_rows[i]).isEmpty()) {
				typing = true;
				updateRow(i);
			}
		}
		if (!typing) {
			_typingAnimation.stop();
		}
	});
	_session->typing().changes(
	) | rpl::on_next([=](const QString &id) {
		typingChanged(id);
	}, lifetime());
	_session->service()->searchResults(
	) | rpl::filter([=](const Data::SearchResults &results) {
		return (results.query == _query)
			&& (results.conversationId == _searchInChat);
	}) | rpl::on_next([=](Data::SearchResults &&results) {
		_found = std::move(results.results);
		_searching = false;
		rebuild();
	}, lifetime());
	rebuild();
}

void List::setActive(const QString &id) {
	if (_active == id) {
		return;
	}
	_active = id;
	update();
}

void List::setQuery(const QString &query) {
	const auto trimmed = query.trimmed();
	if (_query == trimmed) {
		return;
	}
	_query = trimmed;
	_found.clear();
	_activeMessage = 0;
	_searching = !_query.isEmpty();
	if (_query.isEmpty()) {
		_searchTimer.cancel();
	} else {
		_searchTimer.callOnce(kSearchDelay);
	}
	rebuild();
}

void List::setSearchInChat(const QString &id) {
	if (_searchInChat == id) {
		return;
	}
	_searchInChat = id;
	_found.clear();
	_activeMessage = 0;
	_searching = !_query.isEmpty();
	if (_searching) {
		_searchTimer.callOnce(kSearchDelay);
	}
	rebuild();
}

void List::setArchive(bool shown) {
	if (_archive != shown) {
		_archive = shown;
		rebuild();
	}
}

rpl::producer<QString> List::chosen() const {
	return _chosen.events();
}

auto List::messageChosen() const
-> rpl::producer<std::pair<QString, int64>> {
	return _messageChosen.events();
}

rpl::producer<> List::archiveRequests() const {
	return _archiveRequests.events();
}

rpl::producer<QString> List::openInWindowRequests() const {
	return _openInWindowRequests.events();
}

rpl::producer<QString> List::chatDeleted() const {
	return _chatDeleted.events();
}

auto List::scrollToRequests() const -> rpl::producer<std::pair<int, int>> {
	return _scrollToRequests.events();
}

bool List::empty() const {
	return _empty.current();
}

rpl::producer<bool> List::emptyValue() const {
	return _empty.value();
}

auto List::chatRow(const Data::Conversation &conversation) const -> Row {
	auto row = Row{
		.id = conversation.id,
		.group = conversation.group,
		.self = _session->isSelf(conversation.id),
		.media = conversation.previewMedia,
		.date = (conversation.lastActivity
			? Ui::FormatDialogDate(conversation.lastActivity)
			: QString()),
		.unread = conversation.unread,
		.muted = conversation.muted,
		.markedUnread = conversation.markedUnread,
		.pinned = conversation.pinned,
	};
	if (conversation.group && !conversation.previewAuthor.isEmpty()) {
		const auto &author = conversation.previewAuthor;
		row.author = (_session->isSelf(author)
			? u"You"_q
			: Data::FirstName(_session->name(author))) + ':';
	}
	row.name.setText(st::semiboldTextStyle, conversation.title);
	// Contacts we never wrote with show their number instead.
	row.preview.setText(
		st::defaultTextStyle,
		conversation.lastActivity
			? conversation.preview.simplified()
			: conversation.phone);
	return row;
}

void List::rebuild() {
	_rows.clear();
	if (!_searchInChat.isEmpty()) {
		if (!_query.isEmpty()) {
			addSearchResults();
		}
	} else if (_query.isEmpty()) {
		addChats();
	} else {
		addSearchResults();
	}
	auto top = 0;
	for (auto &row : _rows) {
		row.top = top;
		top += rowHeight(row);
	}
	_over = _pressed = -1;
	resizeToWidth(width());
	update();
	_empty = _rows.empty() && !_searching;
}

void List::addChats() {
	const auto &conversations = _session->conversations();
	auto archived = std::vector<const Data::Conversation*>();
	for (const auto &conversation : conversations) {
		if (!conversation.lastActivity) {
			continue;
		} else if (conversation.archived != _archive) {
			if (conversation.archived) {
				archived.push_back(&conversation);
			}
			continue;
		}
		_rows.push_back(chatRow(conversation));
	}
	if (archived.empty()) {
		return;
	}
	// Like Telegram's archive: a row on top, listing who is inside.
	auto row = Row{ .kind = Kind::Archive, .muted = true };
	auto names = QStringList();
	for (const auto conversation : archived) {
		row.unread += conversation->unread;
		names.push_back(conversation->title);
	}
	row.name.setText(st::semiboldTextStyle, u"Archived chats"_q);
	row.preview.setText(st::defaultTextStyle, names.join(u", "_q));
	_rows.insert(begin(_rows), std::move(row));
}

void List::addSearchResults() {
	const auto matches = [&](const QString &text) {
		return text.contains(_query, Qt::CaseInsensitive);
	};
	const auto inChat = !_searchInChat.isEmpty();
	for (const auto &conversation : _session->conversations()) {
		if (inChat) {
			break;
		}
		const auto contact = !conversation.group
			&& !conversation.title.isEmpty();
		if ((conversation.lastActivity || contact)
			&& (matches(conversation.title)
				|| (!conversation.group && matches(conversation.phone)))) {
			_rows.push_back(chatRow(conversation));
		}
	}
	if (_found.empty()) {
		return;
	}
	auto header = Row{ .kind = Kind::Header };
	header.name.setText(
		st::semiboldTextStyle,
		(_found.size() == 1)
			? u"Found 1 message"_q
			: u"Found %1 messages"_q.arg(_found.size()));
	_rows.push_back(std::move(header));
	for (const auto &found : _found) {
		const auto conversation = _session->conversation(
			found.conversationId);
		auto row = Row{
			.kind = Kind::Found,
			.id = found.conversationId,
			.messageId = found.messageId,
			.group = conversation && conversation->group,
			.self = _session->isSelf(found.conversationId),
			.date = Ui::FormatDialogDate(found.sentAt),
		};
		if (inChat) {
			// Like Telegram: who wrote it instead of the chat.
			const auto self = found.outgoing
				|| _session->isSelf(found.author);
			const auto &profile = _session->service()->selfProfile();
			row.photo = found.author;
			row.group = false;
			row.self = false;
			row.name.setText(
				st::semiboldTextStyle,
				(self && !profile.name.isEmpty())
					? profile.name
					: self
					? u"You"_q
					: _session->name(found.author));
		} else {
			if (found.outgoing) {
				row.author = u"You:"_q;
			} else if (row.group) {
				row.author = Data::FirstName(_session->name(found.author)) + ':';
			}
			row.name.setText(
				st::semiboldTextStyle,
				_session->name(found.conversationId));
		}
		row.preview.setText(st::defaultTextStyle, found.text.simplified());
		_rows.push_back(std::move(row));
	}
}

int List::rowHeight(const Row &row) const {
	return (row.kind == Kind::Header)
		? st::dialogsSearchHeaderHeight
		: st::dialogsRowHeight;
}

int List::resizeGetHeight(int newWidth) {
	return _rows.empty() ? 0 : (_rows.back().top + rowHeight(_rows.back()));
}

void List::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto clip = e->rect();
	Window::Theme::FillPanel(p, this, clip, st::dialogsBg);
	for (auto i = 0, count = int(_rows.size()); i != count; ++i) {
		const auto &row = _rows[i];
		if (row.top > clip.bottom()) {
			break;
		} else if (row.top + rowHeight(row) <= clip.top()) {
			continue;
		}
		if (row.kind == Kind::Header) {
			paintHeader(p, row);
		} else {
			const auto active = (row.kind == Kind::Chat)
				? (row.id == _active)
				: (row.kind == Kind::Found)
				? (row.messageId == _activeMessage)
				: false;
			paintRow(p, row, (i == _over), active);
		}
	}
}

void List::paintHeader(Painter &p, const Row &row) {
	p.fillRect(
		0,
		row.top,
		width(),
		st::dialogsSearchHeaderHeight,
		st::searchedBarBg);
	p.setPen(st::searchedBarFg);
	row.name.drawLeftElided(
		p,
		st::dialogsPadding.left(),
		row.top + st::dialogsSearchHeaderTop,
		width() - st::dialogsPadding.left() - st::dialogsPadding.right(),
		width());
}

QString List::typingText(const Row &row) const {
	return (row.kind == Kind::Chat)
		? _session->typingText(row.id)
		: QString();
}

void List::typingChanged(const QString &id) {
	for (auto i = 0, count = int(_rows.size()); i != count; ++i) {
		if (_rows[i].id == id) {
			updateRow(i);
		}
	}
	const auto typing = ranges::any_of(_rows, [&](const Row &row) {
		return !typingText(row).isEmpty();
	});
	if (!typing) {
		_typingAnimation.stop();
	} else if (!_typingAnimation.animating()) {
		_typingAnimation.start();
	}
}

void List::paintRow(Painter &p, const Row &row, bool over, bool active) {
	const auto top = row.top;
	const auto full = QRect(0, top, width(), st::dialogsRowHeight);
	if (active || over) {
		const auto pill = full.marginsRemoved(st::dialogsRowMargin);
		const auto radius = st::dialogsRowRadius;
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(active ? st::dialogsBgActive : st::dialogsBgOver);
		p.drawRoundedRect(pill, radius, radius);
	}
	const auto &padding = st::dialogsPadding;
	const auto photo = QRect(
		padding.left(),
		top + padding.top(),
		st::dialogsPhotoSize,
		st::dialogsPhotoSize);
	if (row.kind == Kind::Archive) {
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::historyPeerArchiveUserpicBg);
		p.drawEllipse(photo);
		st::dialogsArchiveUserpic.paintInCenter(p, photo);
	} else if (row.self) {
		Ui::PaintNotesUserpic(p, photo);
	} else {
		const auto &id = row.photo.isEmpty() ? row.id : row.photo;
		Ui::PaintUserpic(
			p,
			photo,
			_session->userpic(id, st::dialogsPhotoSize),
			id,
			row.name.toString());
	}

	const auto left = st::dialogsNameLeft;
	const auto right = width() - padding.right();

	auto dateWidth = 0;
	if (!row.date.isEmpty()) {
		dateWidth = st::dialogsDateFont->width(row.date);
		p.setFont(st::dialogsDateFont);
		p.setPen(active
			? st::dialogsDateFgActive
			: over
			? st::dialogsDateFgOver
			: st::dialogsDateFg);
		p.drawTextLeft(
			right - dateWidth,
			top + st::dialogsNameTop,
			width(),
			row.date);
	}
	auto nameLeft = left;
	if (row.group) {
		const auto &icon = active
			? st::dialogsChatIcon.active
			: over
			? st::dialogsChatIcon.over
			: st::dialogsChatIcon.icon;
		icon.paint(p, nameLeft, top + st::dialogsNameTop, width());
		nameLeft += icon.width() + st::dialogsChatTypeSkip;
	}
	p.setPen(active
		? st::dialogsNameFgActive
		: over
		? st::dialogsNameFgOver
		: st::dialogsNameFg);
	row.name.drawLeftElided(
		p,
		nameLeft,
		top + st::dialogsNameTop,
		std::max(right - nameLeft - dateWidth - st::dialogsDateSkip, 0),
		width());

	auto previewRight = right;
	if (row.unread > 0) {
		const auto text = QString::number(row.unread);
		const auto height = st::dialogsUnreadHeight;
		const auto textWidth = st::dialogsUnreadFont->width(text);
		const auto badgeWidth = std::max(
			textWidth + 2 * st::dialogsUnreadPadding,
			height);
		const auto badge = QRect(
			right - badgeWidth,
			top + st::dialogsUnreadTop,
			badgeWidth,
			height);
		{
			auto hq = PainterHighQualityEnabler(p);
			p.setPen(Qt::NoPen);
			p.setBrush(active
				? (row.muted
					? st::dialogsUnreadBgMutedActive
					: st::dialogsUnreadBgActive)
				: row.muted
				? st::dialogsUnreadBgMuted
				: st::dialogsUnreadBg);
			p.drawRoundedRect(badge, height / 2., height / 2.);
		}
		p.setFont(st::dialogsUnreadFont);
		p.setPen(active ? st::dialogsUnreadFgActive : st::dialogsUnreadFg);
		p.drawText(badge, text, QTextOption(Qt::AlignCenter));
		previewRight -= badgeWidth + st::dialogsDateSkip;
	} else if (row.markedUnread) {
		// Telegram's badge without a number.
		const auto height = st::dialogsUnreadHeight;
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(active
			? (row.muted
				? st::dialogsUnreadBgMutedActive
				: st::dialogsUnreadBgActive)
			: row.muted
			? st::dialogsUnreadBgMuted
			: st::dialogsUnreadBg);
		p.drawEllipse(
			right - height,
			top + st::dialogsUnreadTop,
			height,
			height);
		previewRight -= height + st::dialogsDateSkip;
	} else if (row.pinned && row.kind == Kind::Chat && _query.isEmpty()) {
		const auto &icon = active
			? st::dialogsPinnedIcon.active
			: over
			? st::dialogsPinnedIcon.over
			: st::dialogsPinnedIcon.icon;
		icon.paint(
			p,
			right - icon.width(),
			top + st::dialogsUnreadTop
				+ (st::dialogsUnreadHeight - icon.height()) / 2,
			width());
		previewRight -= icon.width() + st::dialogsDateSkip;
	}
	auto previewLeft = left;
	const auto paintService = [&](const QString &text) {
		const auto &font = st::dialogsTextFont;
		const auto elided = font->elided(
			text,
			std::max(previewRight - previewLeft, 0));
		p.setFont(font);
		p.setPen(active
			? st::dialogsTextFgServiceActive
			: over
			? st::dialogsTextFgServiceOver
			: st::dialogsTextFgService);
		p.drawTextLeft(previewLeft, top + st::dialogsTextTop, width(), elided);
		previewLeft += font->width(elided) + font->spacew;
	};
	if (const auto typing = typingText(row); !typing.isEmpty()) {
		Ui::PaintTypingDots(
			p,
			(active
				? st::dialogsTextFgServiceActive
				: over
				? st::dialogsTextFgServiceOver
				: st::dialogsTextFgService),
			previewLeft,
			top + st::dialogsTextTop + st::dialogsTextFont->ascent,
			crl::now());
		previewLeft += Ui::TypingDotsWidth();
		paintService(typing);
		return;
	}
	if (!row.author.isEmpty()) {
		paintService(row.author);
	}
	if (!row.media.isEmpty()) {
		paintService(row.preview.isEmpty() ? row.media : (row.media + ','));
	}
	p.setPen(active
		? st::dialogsTextFgActive
		: over
		? st::dialogsTextFgOver
		: st::dialogsTextFg);
	row.preview.drawLeftElided(
		p,
		previewLeft,
		top + st::dialogsTextTop,
		std::max(previewRight - previewLeft, 0),
		width());
}

int List::rowAt(QPoint position) const {
	if (position.y() < 0 || !rect().contains(position)) {
		return -1;
	}
	const auto i = ranges::upper_bound(
		_rows,
		position.y(),
		ranges::less(),
		&Row::top);
	if (i == begin(_rows)) {
		return -1;
	}
	const auto index = int(i - begin(_rows)) - 1;
	return (_rows[index].kind == Kind::Header) ? -1 : index;
}

void List::updateRow(int index) {
	if (index >= 0 && index < int(_rows.size())) {
		const auto &row = _rows[index];
		update(0, row.top, width(), rowHeight(row));
	}
}

void List::updateOver(QPoint position) {
	setOver(rowAt(position));
}

void List::setOver(int index) {
	if (_over != index) {
		updateRow(_over);
		_over = index;
		updateRow(_over);
		setCursor((_over >= 0) ? style::cur_pointer : style::cur_default);
	}
}

void List::selectSkip(int direction) {
	if (_over < 0 && direction < 0) {
		return;
	}
	const auto count = int(_rows.size());
	auto index = (_over < 0) ? 0 : (_over + direction);
	while (index >= 0
		&& index < count
		&& _rows[index].kind == Kind::Header) {
		index += direction;
	}
	if (index < 0 || index >= count) {
		return;
	}
	setOver(index);
	const auto &row = _rows[index];
	_scrollToRequests.fire({ row.top, row.top + rowHeight(row) });
}

bool List::chooseSelected() {
	auto index = _over;
	if (index < 0) {
		// Enter picks the first thing found.
		const auto i = ranges::find_if(_rows, [](const Row &row) {
			return (row.kind != Kind::Header);
		});
		if (_query.isEmpty() || i == end(_rows)) {
			return false;
		}
		index = int(i - begin(_rows));
	}
	choose(index);
	return true;
}

void List::choose(int index) {
	const auto &row = _rows[index];
	switch (row.kind) {
	case Kind::Chat: _chosen.fire_copy(row.id); break;
	case Kind::Archive: _archiveRequests.fire({}); break;
	case Kind::Found:
		_activeMessage = row.messageId;
		update();
		_messageChosen.fire({ row.id, row.messageId });
		break;
	case Kind::Header: break;
	}
}

void List::mouseMoveEvent(QMouseEvent *e) {
	updateOver(e->pos());
}

void List::mousePressEvent(QMouseEvent *e) {
	updateOver(e->pos());
	if (e->button() == Qt::LeftButton) {
		_pressed = _over;
	}
}

void List::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, -1);
	updateOver(e->pos());
	if (pressed < 0 || pressed != _over || e->button() != Qt::LeftButton) {
		return;
	}
	choose(pressed);
}

void List::leaveEventHook(QEvent *e) {
	updateOver(QPoint(-1, -1));
}

void List::contextMenuEvent(QContextMenuEvent *e) {
	const auto index = rowAt(e->pos());
	if (index < 0 || _rows[index].kind != Kind::Chat) {
		return;
	}
	showChatMenu(_rows[index].id, e->globalPos());
}

void List::showChatMenu(const QString &id, QPoint globalPosition) {
	const auto conversation = _session->conversation(id);
	if (!conversation) {
		return;
	}
	_menu = base::make_unique_q<Ui::PopupMenu>(this, st::historyChatMenu);
	const auto addAction = Ui::Menu::CreateAddActionCallback(_menu.get());
	const auto service = _session->service();
	const auto self = _session->isSelf(id);
	addAction(u"Open in new window"_q, [=] {
		_openInWindowRequests.fire_copy(id);
	}, &st::dialogsMenuIconNewWindow);
	addAction({ .isSeparator = true });
	const auto archived = conversation->archived;
	addAction(archived ? u"Unarchive"_q : u"Archive"_q, [=] {
		service->setArchived(id, !archived);
	}, archived ? &st::dialogsMenuIconUnarchive : &st::dialogsMenuIconArchive);
	if (!archived) {
		const auto pinned = (conversation->pinned != 0);
		addAction(pinned ? u"Unpin"_q : u"Pin"_q, [=] {
			service->setPinned(id, !pinned);
		}, pinned ? &st::dialogsMenuIconUnpin : &st::dialogsMenuIconPin);
	}
	if (self) {
	} else if (conversation->muted) {
		addAction(u"Unmute notifications"_q, [=] {
			service->setMutedUntil(id, 0);
		}, &st::historyMenuIconUnmute);
	} else {
		addAction({
			.text = u"Mute notifications"_q,
			.icon = &st::historyMenuIconMute,
			.fillSubmenu = [=](not_null<Ui::PopupMenu*> menu) {
				Ui::FillMuteMenu(menu, [=](uint64 until) {
					service->setMutedUntil(id, until);
				});
			},
		});
	}
	const auto unread = (conversation->unread > 0)
		|| conversation->markedUnread;
	addAction(unread ? u"Mark as read"_q : u"Mark as unread"_q, [=] {
		if (unread) {
			service->markRead(id);
		} else {
			service->setMarkedUnread(id, true);
		}
	}, unread ? &st::dialogsMenuIconMarkRead : &st::dialogsMenuIconMarkUnread);
	const auto session = _session;
	const auto showBox = _showBox;
	addAction(u"Clear history"_q, [=] {
		History::ConfirmClearHistory(session, id, showBox);
	}, &st::historyMenuIconClear);
	const auto weak = QPointer<List>(this);
	addAction({
		.text = u"Delete chat"_q,
		.handler = [=] {
			History::ConfirmDeleteChat(session, id, showBox, [=] {
				if (weak) {
					weak->_chatDeleted.fire_copy(id);
				}
			});
		},
		.icon = &st::historyMenuIconDeleteChat,
		.isAttention = true,
	});
	_menu->popup(globalPosition);
}

} // namespace Dialogs
