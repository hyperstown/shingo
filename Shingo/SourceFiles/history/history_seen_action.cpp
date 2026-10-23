// This file is part of Shingo, a native Signal client.
#include "history/history_seen_action.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "ui/emoji_config.h"
#include "ui/format.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/ui_utility.h"
#include "ui/userpic.h"
#include "ui/widgets/menu/menu.h"
#include "ui/widgets/menu/menu_item_base.h"
#include "ui/widgets/popup_menu.h"

#include "styles/palette.h"
#include "styles/style_history.h"
#include "styles/style_widgets.h"

namespace History {
namespace {

constexpr auto kMaxUserpics = 3;

struct Reader {
	QString id;
	QString name;
	uint64 at = 0;
	bool read = false;
	// Shown instead of the time in the list of who reacted.
	QString emoji;
};

// Readers first, newest first, then those it was only delivered to.
[[nodiscard]] std::vector<Reader> Readers(
		not_null<Data::Session*> session,
		const std::vector<Data::Receipt> &receipts) {
	auto result = std::vector<Reader>();
	for (const auto &receipt : receipts) {
		result.push_back({
			.id = receipt.recipient,
			.name = session->name(receipt.recipient),
			.at = receipt.readAt ? receipt.readAt : receipt.deliveredAt,
			.read = (receipt.readAt != 0),
		});
	}
	ranges::stable_sort(result, [](const Reader &a, const Reader &b) {
		return (a.read != b.read) ? a.read : (a.at > b.at);
	});
	return result;
}

void PaintReaderUserpic(
		QPainter &p,
		not_null<Data::Session*> session,
		const Reader &reader,
		QRect rect) {
	Ui::PaintUserpic(
		p,
		rect,
		session->userpic(reader.id, rect.width()),
		reader.id,
		reader.name);
}

class ReaderAction final : public Ui::Menu::ItemBase {
public:
	ReaderAction(
		not_null<Ui::PopupMenu*> menu,
		not_null<Data::Session*> session,
		Reader reader);

	bool isEnabled() const override;
	not_null<QAction*> action() const override;

protected:
	int contentHeight() const override;

private:
	void paint(QPainter &p);

	const not_null<Data::Session*> _session;
	const not_null<QAction*> _dummyAction;
	const style::Menu &_st;
	const Reader _reader;
	const QString _date;

};

ReaderAction::ReaderAction(
	not_null<Ui::PopupMenu*> menu,
	not_null<Data::Session*> session,
	Reader reader)
: ItemBase(menu->menu(), menu->menu()->st())
, _session(session)
, _dummyAction(Ui::CreateChild<QAction>(menu->menu().get()))
, _st(menu->menu()->st())
, _reader(std::move(reader))
, _date(!_reader.at
	? QString()
	: (_reader.read ? QString() : u"delivered "_q)
		+ Ui::FormatSeenTime(_reader.at)) {
	const auto dateLeft = _reader.read ? st::historySeenDateSkip : 0;
	const auto emoji = _reader.emoji.isEmpty()
		? 0
		: (st::historySeenEmojiSkip + Ui::Emoji::GetSizeNormal() / style::DevicePixelRatio());
	setMinWidth(st::historySeenNameLeft
		+ std::max(
			_st.itemStyle.font->width(_reader.name),
			dateLeft + st::historySeenDateFont->width(_date))
		+ emoji
		+ _st.itemPadding.right());
	fitToMenuWidth();
	paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(this);
		paint(p);
	}, lifetime());
	enableMouseSelecting();
}

bool ReaderAction::isEnabled() const {
	return true;
}

not_null<QAction*> ReaderAction::action() const {
	return _dummyAction;
}

int ReaderAction::contentHeight() const {
	return st::historySeenPhotoSize + 2 * st::historySeenPhotoSkip;
}

void ReaderAction::paint(QPainter &p) {
	const auto selected = isSelected();
	p.fillRect(rect(), selected ? _st.itemBgOver : _st.itemBg);
	paintRipple(p, 0, 0);

	const auto size = st::historySeenPhotoSize;
	PaintReaderUserpic(
		p,
		_session,
		_reader,
		QRect(st::historySeenPhotoLeft, (height() - size) / 2, size, size));

	const auto left = st::historySeenNameLeft;
	auto available = width() - left - _st.itemPadding.right();
	if (!_reader.emoji.isEmpty()) {
		const auto ratio = style::DevicePixelRatio();
		const auto size = Ui::Emoji::GetSizeNormal();
		const auto x = width() - _st.itemPadding.right() - size / ratio;
		if (const auto emoji = Ui::Emoji::Find(_reader.emoji)) {
			Ui::Emoji::Draw(p, emoji, size, x, (height() - size / ratio) / 2);
		}
		available -= size / ratio + st::historySeenEmojiSkip;
	}
	const auto nameTop = _date.isEmpty()
		? (height() - _st.itemStyle.font->height) / 2
		: st::historySeenNameTop;
	p.setFont(_st.itemStyle.font);
	p.setPen(selected ? _st.itemFgOver : _st.itemFg);
	p.drawText(
		QRect(left, nameTop, available, _st.itemStyle.font->height),
		Qt::AlignLeft | Qt::AlignTop,
		_st.itemStyle.font->elided(_reader.name, available));
	if (_date.isEmpty()) {
		return;
	}

	auto dateLeft = left;
	if (_reader.read) {
		const auto &checks = selected
			? st::historySeenDateChecksOver
			: st::historySeenDateChecks;
		checks.paint(
			p,
			QPoint(left, st::historySeenDateTop)
				+ st::historySeenDateChecksPosition,
			width());
		dateLeft += st::historySeenDateSkip;
	}
	const auto &font = st::historySeenDateFont;
	p.setFont(font);
	p.setPen(selected ? _st.itemFgShortcutOver : _st.itemFgShortcut);
	p.drawText(
		QRect(dateLeft, st::historySeenDateTop, available, font->height),
		Qt::AlignLeft | Qt::AlignTop,
		font->elided(_date, available - (dateLeft - left)));
}

// One compact line with an icon, like Telegram's "when read" rows.
class WhenAction final : public Ui::Menu::ItemBase {
public:
	struct Content {
		const style::icon *icon = nullptr;
		QString text;
		bool loading = false;
	};

	WhenAction(
		not_null<Ui::PopupMenu*> menu,
		rpl::producer<Content> content);

	bool isEnabled() const override;
	not_null<QAction*> action() const override;

protected:
	int contentHeight() const override;

private:
	void paint(QPainter &p);

	const not_null<QAction*> _dummyAction;
	const style::Menu &_st;
	Content _content;

};

WhenAction::WhenAction(
	not_null<Ui::PopupMenu*> menu,
	rpl::producer<Content> content)
: ItemBase(menu->menu(), menu->menu()->st())
, _dummyAction(Ui::CreateChild<QAction>(menu->menu().get()))
, _st(menu->menu()->st()) {
	setAttribute(Qt::WA_TransparentForMouseEvents);
	const auto &padding = st::historyWhenPadding;
	setMinWidth(padding.left()
		+ st::historyWhenFont->width(u"delivered yesterday at 00:00 AM"_q)
		+ padding.right());
	fitToMenuWidth();
	std::move(
		content
	) | rpl::on_next([=](Content &&content) {
		_content = std::move(content);
		update();
	}, lifetime());
	paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(this);
		paint(p);
	}, lifetime());
}

bool WhenAction::isEnabled() const {
	return false;
}

not_null<QAction*> WhenAction::action() const {
	return _dummyAction;
}

int WhenAction::contentHeight() const {
	const auto &padding = st::historyWhenPadding;
	return padding.top() + st::historyWhenFont->height + padding.bottom();
}

void WhenAction::paint(QPainter &p) {
	p.fillRect(rect(), _st.itemBg);
	if (_content.icon) {
		_content.icon->paint(p, st::historyWhenIconPosition, width());
	}
	const auto &padding = st::historyWhenPadding;
	const auto &font = st::historyWhenFont;
	const auto available = width() - padding.left() - padding.right();
	p.setFont(font);
	p.setPen(_content.loading ? _st.itemFgDisabled : _st.itemFg);
	p.drawText(
		QRect(padding.left(), padding.top(), available, font->height),
		Qt::AlignLeft | Qt::AlignTop,
		font->elided(_content.text, available));
}

class SeenAction final : public Ui::Menu::ItemBase {
public:
	SeenAction(
		not_null<Ui::PopupMenu*> menu,
		not_null<Data::Session*> session,
		const Data::Message &message);
	// Who reacted, instead of who saw it.
	SeenAction(
		not_null<Ui::PopupMenu*> menu,
		not_null<Data::Session*> session,
		std::vector<Reader> reactors);

	bool isEnabled() const override;
	not_null<QAction*> action() const override;

protected:
	int contentHeight() const override;

private:
	void apply(const std::vector<Data::Receipt> &receipts);
	[[nodiscard]] QString computeText() const;
	void populateSubmenu();
	void paint(QPainter &p);
	[[nodiscard]] int userpicsCount() const;
	[[nodiscard]] int userpicsWidth() const;

	const not_null<Ui::PopupMenu*> _menu;
	const not_null<Data::Session*> _session;
	const not_null<QAction*> _dummyAction;
	const style::Menu &_st;
	const Data::Message _message;
	const bool _group = false;
	const bool _reactions = false;
	bool _loaded = false;
	std::vector<Reader> _readers;
	QString _text;

};

SeenAction::SeenAction(
	not_null<Ui::PopupMenu*> menu,
	not_null<Data::Session*> session,
	const Data::Message &message)
: ItemBase(menu->menu(), menu->menu()->st())
, _menu(menu)
, _session(session)
, _dummyAction(Ui::CreateChild<QAction>(menu->menu().get()))
, _st(menu->menu()->st())
, _message(message)
, _group([&] {
	const auto conversation = session->conversation(message.conversationId);
	return conversation && conversation->group;
}())
, _text(computeText()) {
	const auto &padding = st::historySeenPadding;
	const auto &font = _st.itemStyle.font;
	setMinWidth(padding.left()
		+ font->width(u"Delivered yesterday at 00:00 AM"_q)
		+ (_group ? (font->spacew + userpicsWidth()) : 0)
		+ padding.right());
	fitToMenuWidth();

	const auto service = _session->service();
	service->receiptsLoaded(
	) | rpl::filter([=](const Data::MessageReceipts &loaded) {
		return (loaded.messageId == _message.id);
	}) | rpl::on_next([=](const Data::MessageReceipts &loaded) {
		apply(loaded.receipts);
	}, lifetime());

	paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(this);
		paint(p);
	}, lifetime());
	enableMouseSelecting();

	service->loadReceipts(_message.id);
}

SeenAction::SeenAction(
	not_null<Ui::PopupMenu*> menu,
	not_null<Data::Session*> session,
	std::vector<Reader> reactors)
: ItemBase(menu->menu(), menu->menu()->st())
, _menu(menu)
, _session(session)
, _dummyAction(Ui::CreateChild<QAction>(menu->menu().get()))
, _st(menu->menu()->st())
, _group(true)
, _reactions(true)
, _loaded(true)
, _readers(std::move(reactors)) {
	_text = computeText();
	const auto &padding = st::historySeenPadding;
	const auto &font = _st.itemStyle.font;
	setMinWidth(padding.left()
		+ font->width(_text)
		+ font->spacew
		+ userpicsWidth()
		+ padding.right());
	fitToMenuWidth();
	paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(this);
		paint(p);
	}, lifetime());
	enableMouseSelecting();
	Ui::PostponeCall(this, [=] { populateSubmenu(); });
}

void SeenAction::apply(const std::vector<Data::Receipt> &receipts) {
	_loaded = true;
	_readers = Readers(_session, receipts);
	_text = computeText();
	_dummyAction->setEnabled(isEnabled());
	setPointerCursor(isEnabled());
	if (!isEnabled()) {
		setSelected(false);
	}
	// The submenu needs this row to be in the menu already.
	Ui::PostponeCall(this, [=] { populateSubmenu(); });
	update();
}

QString SeenAction::computeText() const {
	using Status = Data::MessageStatus;
	if (!_loaded) {
		return u"Loading…"_q;
	} else if (_reactions) {
		return (_readers.size() == 1)
			? _readers.front().name
			: u"%1 Reactions"_q.arg(_readers.size());
	}
	const auto read = ranges::count(_readers, true, &Reader::read);
	if (read == 1) {
		return _readers.front().name;
	} else if (read > 1) {
		return u"%1 Seen"_q.arg(read);
	} else if (!_readers.empty()) {
		return u"Delivered to %1"_q.arg(_readers.size());
	}
	// Messages from before receipts were kept only know their status.
	return (_message.status == Status::Read)
		? u"Seen"_q
		: (_message.status == Status::Delivered)
		? u"Delivered"_q
		: u"Nobody has seen it yet"_q;
}

void SeenAction::populateSubmenu() {
	if (!_group || _readers.empty()) {
		_menu->removeSubmenu(action());
		return;
	}
	const auto submenu = _menu->ensureSubmenu(action(), st::historySeenMenu);
	submenu->clearActions();
	for (const auto &reader : _readers) {
		submenu->addAction(base::make_unique_q<ReaderAction>(
			submenu,
			_session,
			reader));
	}
	_menu->checkSubmenuShow();
}

bool SeenAction::isEnabled() const {
	return _group && !_readers.empty();
}

not_null<QAction*> SeenAction::action() const {
	return _dummyAction;
}

int SeenAction::contentHeight() const {
	const auto &padding = st::historySeenPadding;
	return padding.top() + _st.itemStyle.font->height + padding.bottom();
}

int SeenAction::userpicsCount() const {
	if (_reactions) {
		return std::min(int(_readers.size()), kMaxUserpics);
	}
	// Those who read it, or those who got it when nobody read it yet.
	const auto read = int(ranges::count(_readers, true, &Reader::read));
	return std::min(read ? read : int(_readers.size()), kMaxUserpics);
}

int SeenAction::userpicsWidth() const {
	const auto count = userpicsCount();
	const auto size = st::historySeenUserpicSize;
	return count ? (size + (count - 1) * (size - st::historySeenUserpicShift)) : 0;
}

void SeenAction::paint(QPainter &p) {
	const auto enabled = isEnabled();
	const auto selected = enabled && isSelected();
	const auto &bg = selected ? _st.itemBgOver : _st.itemBg;
	p.fillRect(rect(), bg);
	if (enabled) {
		paintRipple(p, 0, 0);
	}
	const auto &icon = !_loaded
		? st::historySeenChecksDisabled
		: _reactions
		? st::historySeenReactions
		: st::historySeenChecks;
	icon.paint(p, st::historySeenIconPosition, width());

	const auto &padding = st::historySeenPadding;
	const auto &font = _st.itemStyle.font;
	const auto pics = _group ? userpicsWidth() : 0;
	const auto available = width()
		- padding.left()
		- padding.right()
		- (pics ? (font->spacew + pics) : 0);
	p.setFont(font);
	p.setPen(!_loaded
		? _st.itemFgDisabled
		: selected
		? _st.itemFgOver
		: _st.itemFg);
	p.drawText(
		QRect(padding.left(), padding.top(), available, font->height),
		Qt::AlignLeft | Qt::AlignTop,
		font->elided(_text, available));

	if (!pics) {
		return;
	}
	const auto size = st::historySeenUserpicSize;
	const auto step = size - st::historySeenUserpicShift;
	const auto count = userpicsCount();
	auto left = width() - padding.right() - pics;
	const auto top = (height() - size) / 2;
	auto hq = PainterHighQualityEnabler(p);
	for (auto i = 0; i != count; ++i) {
		// A ring in the background color separates overlapping userpics.
		const auto stroke = st::historySeenUserpicStroke;
		const auto rect = QRect(left, top, size, size);
		p.setPen(Qt::NoPen);
		p.setBrush(bg);
		p.drawEllipse(rect.marginsAdded({ stroke, stroke, stroke, stroke }));
		PaintReaderUserpic(p, _session, _readers[i], rect);
		left += step;
	}
}

} // namespace

base::unique_qptr<Ui::Menu::ItemBase> CreateReactionsAction(
		not_null<Ui::PopupMenu*> menu,
		not_null<Data::Session*> session,
		const Data::Message &message) {
	auto reactors = std::vector<Reader>();
	for (const auto &reaction : message.reactions) {
		for (const auto &reactor : reaction.reactors) {
			reactors.push_back({
				.id = reactor,
				.name = session->isSelf(reactor)
					? u"You"_q
					: session->name(reactor),
				.emoji = reaction.emoji,
			});
		}
	}
	return base::make_unique_q<SeenAction>(menu, session, std::move(reactors));
}

base::unique_qptr<Ui::Menu::ItemBase> CreateEditedAction(
		not_null<Ui::PopupMenu*> menu,
		uint64 editedAt) {
	return base::make_unique_q<WhenAction>(
		menu,
		rpl::single(WhenAction::Content{
			.icon = &st::historyWhenEdited,
			.text = Ui::FormatSeenTime(editedAt),
		}));
}

base::unique_qptr<Ui::Menu::ItemBase> CreateReadAction(
		not_null<Ui::PopupMenu*> menu,
		not_null<Data::Session*> session,
		const Data::Message &message) {
	using Content = WhenAction::Content;
	const auto service = session->service();
	const auto id = message.id;
	const auto sentAt = message.sentAt;
	auto content = service->receiptsLoaded(
	) | rpl::filter([=](const Data::MessageReceipts &loaded) {
		return (loaded.messageId == id);
	}) | rpl::map([=](const Data::MessageReceipts &loaded) {
		const auto i = ranges::find_if(
			loaded.receipts,
			[](const Data::Receipt &receipt) { return receipt.readAt != 0; });
		if (i != end(loaded.receipts)) {
			return Content{
				.icon = &st::historyWhenRead,
				.text = Ui::FormatSeenTime(i->readAt),
			};
		} else if (!loaded.receipts.empty()) {
			return Content{
				.icon = &st::historyWhenDelivered,
				.text = u"delivered "_q
					+ Ui::FormatSeenTime(loaded.receipts.front().deliveredAt),
			};
		}
		// Messages from before receipts were kept only know their status.
		return Content{
			.icon = &st::historyWhenDelivered,
			.text = u"sent "_q + Ui::FormatSeenTime(sentAt),
		};
	});
	auto result = base::make_unique_q<WhenAction>(
		menu,
		rpl::single(Content{
			.icon = &st::historyWhenDelivered,
			.text = u"Loading…"_q,
			.loading = true,
		}) | rpl::then(std::move(content)));
	service->loadReceipts(id);
	return result;
}

base::unique_qptr<Ui::Menu::ItemBase> CreateSeenAction(
		not_null<Ui::PopupMenu*> menu,
		not_null<Data::Session*> session,
		const Data::Message &message) {
	return base::make_unique_q<SeenAction>(menu, session, message);
}

} // namespace History
