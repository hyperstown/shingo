// This file is part of Shingo, a native Signal client.
#include "dialogs/dialogs_list.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "ui/format.h"
#include "ui/painter.h"
#include "ui/userpic.h"
#include "styles/palette.h"
#include "styles/style_dialogs.h"
#include "styles/style_widgets.h"

namespace Dialogs {
namespace {

// Typing fast searches once, when the typing stops.
constexpr auto kSearchDelay = crl::time(300);

[[nodiscard]] QString FirstName(const QString &name) {
	const auto words = name.split(' ', Qt::SkipEmptyParts);
	return words.isEmpty() ? name : words.front();
}

} // namespace

List::List(QWidget *parent, not_null<Data::Session*> session)
: RpWidget(parent)
, _session(session)
, _searchTimer([=] {
	_session->service()->searchMessages(_query, _searchInChat);
}) {
	setMouseTracking(true);
	_session->conversationsChanged(
	) | rpl::on_next([=] {
		rebuild();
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
	};
	if (conversation.group && !conversation.previewAuthor.isEmpty()) {
		const auto &author = conversation.previewAuthor;
		row.author = (_session->isSelf(author)
			? u"You"_q
			: FirstName(_session->name(author))) + ':';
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
				row.author = FirstName(_session->name(found.author)) + ':';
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
	p.fillRect(clip, st::dialogsBg);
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

void List::paintRow(Painter &p, const Row &row, bool over, bool active) {
	const auto top = row.top;
	const auto full = QRect(0, top, width(), st::dialogsRowHeight);
	if (active) {
		p.fillRect(full, st::dialogsBgActive);
	} else if (over) {
		p.fillRect(full, st::dialogsBgOver);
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

} // namespace Dialogs
