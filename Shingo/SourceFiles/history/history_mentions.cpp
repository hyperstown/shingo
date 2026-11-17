// This file is part of Shingo, a native Signal client.
#include "history/history_mentions.h"

#include "base/event_filter.h"
#include "core/core_service.h"
#include "data/data_session.h"
#include "data/data_text.h"
#include "ui/painter.h"
#include "ui/pill_button.h"
#include "ui/qt_object_factory.h"
#include "ui/userpic.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/scroll_area.h"
#include "window/window_theme.h"
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_history.h"
#include "styles/style_widgets.h"

#include <QtGui/QTextBlock>
#include <QtWidgets/QTextEdit>

namespace History {
namespace {

// Signal-Desktop's MemberRepository matches at most this much.
constexpr auto kMaxQueryLength = 32;

struct Query {
	// Where the "@" is in the field's document.
	int from = 0;
	QString text;
};

// What follows an "@" before the cursor, Signal-Desktop's MENTION_REGEX:
// letters, numbers, "-" and "+", the "@" not ending a word. Not once
// the "@" starts a mention already.
[[nodiscard]] std::optional<Query> FindQuery(
		not_null<const Ui::InputField*> field) {
	const auto cursor = field->textCursor();
	if (cursor.hasSelection()) {
		return std::nullopt;
	}
	const auto block = cursor.block();
	const auto text = block.text();
	const auto end = cursor.positionInBlock();
	const auto part = [](QChar ch) {
		return ch.isLetterOrNumber()
			|| ch.isMark()
			|| (ch == '-')
			|| (ch == '+');
	};
	auto start = end;
	while (start > 0
		&& end - start <= kMaxQueryLength
		&& part(text[start - 1])) {
		--start;
	}
	if (start == 0
		|| text[start - 1] != '@'
		|| end - start > kMaxQueryLength) {
		return std::nullopt;
	}
	const auto at = start - 1;
	if (at > 0 && (text[at - 1].isLetterOrNumber() || text[at - 1] == '_')) {
		return std::nullopt;
	}
	const auto position = block.position() + at;
	const auto tags = field->getTextWithTagsPart(position, position + 1).tags;
	for (const auto &tag : tags) {
		for (const auto &id : TextUtilities::SplitTags(tag.id)) {
			if (!Data::MentionFromUrl(id.toString()).isEmpty()) {
				return std::nullopt;
			}
		}
	}
	return Query{ position, text.mid(start, end - start) };
}

// Lower case without accents, like Signal-Desktop's removeDiacritics.
[[nodiscard]] QString Simplified(const QString &text) {
	const auto decomposed = text.normalized(QString::NormalizationForm_KD);
	auto result = QString();
	result.reserve(decomposed.size());
	for (const auto ch : decomposed) {
		if (!ch.isMark()) {
			result.append(ch.toLower());
		}
	}
	return result;
}

// The start of the name or of one of its words, like Telegram's search,
// or of the phone number.
[[nodiscard]] bool Matches(
		const QString &name,
		const QString &phone,
		const QString &query) {
	if (query.isEmpty()) {
		return true;
	}
	const auto simple = Simplified(name);
	if (simple.startsWith(query)) {
		return true;
	}
	for (const auto &word : simple.split(' ', Qt::SkipEmptyParts)) {
		if (word.startsWith(query)) {
			return true;
		}
	}
	return !phone.isEmpty() && phone.startsWith(query);
}

} // namespace

class MentionsPanel::Inner final : public Ui::RpWidget {
public:
	Inner(QWidget *parent, not_null<MentionsPanel*> panel);

protected:
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;

private:
	const not_null<MentionsPanel*> _panel;

};

MentionsPanel::Inner::Inner(QWidget *parent, not_null<MentionsPanel*> panel)
: RpWidget(parent)
, _panel(panel) {
	setMouseTracking(true);
}

void MentionsPanel::Inner::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto clip = e->rect();
	const auto height = st::historyMentionHeight;
	const auto &shown = _panel->_shown;
	const auto from = std::max(clip.top() / height, 0);
	const auto till = std::min(clip.bottom() / height + 1, int(shown.size()));
	const auto session = _panel->_session;
	for (auto i = from; i < till; ++i) {
		const auto &id = shown[i];
		const auto top = i * height;
		if (i == _panel->_selected) {
			Ui::PaintPill(
				p,
				QRect(0, top, width(), height),
				st::historyMentionsRowMargin,
				st::historyMentionsRowRadius,
				st::windowBgOver);
		}
		const auto size = st::historyMentionPhotoSize;
		const auto &padding = st::historyMentionPadding;
		const auto name = session->name(id);
		Ui::PaintUserpic(
			p,
			QRect(
				padding.left(),
				top + (height - size) / 2,
				size,
				size),
			session->userpic(id, size),
			id,
			name);
		const auto left = padding.left() + size + padding.left();
		auto available = width() - left - padding.right();
		const auto conversation = session->conversation(id);
		const auto phone = (conversation && conversation->phone != name)
			? conversation->phone
			: QString();
		const auto textTop = top + (height - st::semiboldFont->height) / 2;
		p.setFont(st::semiboldFont);
		p.setPen(st::windowBoldFg);
		const auto nameWidth = std::min(
			st::semiboldFont->width(name),
			available);
		p.drawTextLeft(
			left,
			textTop,
			width(),
			st::semiboldFont->elided(name, nameWidth));
		available -= nameWidth + st::historyMentionPhoneSkip;
		if (!phone.isEmpty() && available > 0) {
			p.setFont(st::normalFont);
			p.setPen(st::windowSubTextFg);
			p.drawTextLeft(
				left + nameWidth + st::historyMentionPhoneSkip,
				top + (height - st::normalFont->height) / 2,
				width(),
				st::normalFont->elided(phone, available));
		}
	}
}

void MentionsPanel::Inner::mouseMoveEvent(QMouseEvent *e) {
	const auto index = e->pos().y() / st::historyMentionHeight;
	if (index >= 0 && index < int(_panel->_shown.size())) {
		_panel->select(index);
	}
}

void MentionsPanel::Inner::mousePressEvent(QMouseEvent *e) {
	const auto index = e->pos().y() / st::historyMentionHeight;
	if (e->button() == Qt::LeftButton
		&& index >= 0
		&& index < int(_panel->_shown.size())) {
		_panel->choose(index);
	}
}

MentionsPanel::MentionsPanel(
	QWidget *parent,
	not_null<Data::Session*> session,
	not_null<Ui::InputField*> field)
: RpWidget(parent)
, _session(session)
, _field(field)
, _scroll(Ui::CreateChild<Ui::ScrollArea>(this))
, _inner(_scroll->setOwnedWidget(object_ptr<Inner>(_scroll.get(), this)))
, _shadow(st::historyComposeShadow) {
	hide();
	_field->changes(
	) | rpl::on_next([=] {
		refresh();
	}, lifetime());
	QObject::connect(
		_field->rawTextEdit(),
		&QTextEdit::cursorPositionChanged,
		this,
		[=] { refresh(); });
	base::install_event_filter(this, _field->rawTextEdit(), [=](
			not_null<QEvent*> e) {
		const auto handled = !isHidden()
			&& (e->type() == QEvent::KeyPress)
			&& handleKey(static_cast<QKeyEvent*>(e.get()));
		return handled
			? base::EventFilterResult::Cancel
			: base::EventFilterResult::Continue;
	});
	_session->conversationsChanged(
	) | rpl::on_next([=] {
		_inner->update();
	}, lifetime());
}

void MentionsPanel::setMembers(std::vector<QString> members) {
	members.erase(ranges::remove_if(members, [&](const QString &id) {
		return _session->isSelf(id);
	}), end(members));
	ranges::sort(members, [&](const QString &a, const QString &b) {
		return _session->name(a).compare(
			_session->name(b),
			Qt::CaseInsensitive) < 0;
	});
	_members = std::move(members);
	refresh();
}

void MentionsPanel::moveToBottom(int bottom, int left, int width) {
	_bottom = bottom;
	_left = left;
	_cardWidth = width;
	updateHeight();
}

void MentionsPanel::refresh() {
	const auto query = FindQuery(_field);
	if (!query || query->from != _dismissedAt) {
		_dismissedAt = -1;
	}
	auto shown = std::vector<QString>();
	if (query && _dismissedAt < 0) {
		const auto text = Simplified(query->text);
		for (const auto &id : _members) {
			const auto conversation = _session->conversation(id);
			const auto phone = conversation ? conversation->phone : QString();
			if (Matches(_session->name(id), phone, text)) {
				shown.push_back(id);
			}
		}
	}
	if (shown != _shown) {
		_shown = std::move(shown);
		_selected = 0;
		_scroll->scrollToY(0);
	}
	setVisible(!_shown.empty());
	if (!_shown.empty()) {
		raise();
	}
	updateHeight();
	_inner->update();
}

void MentionsPanel::updateHeight() {
	const auto full = int(_shown.size()) * st::historyMentionHeight;
	const auto padding = st::historyMentionsPadding;
	const auto height = std::min(full, st::historyMentionsMaxHeight)
		+ 2 * padding;
	const auto card = QRect(
		_left,
		_bottom - st::historyMentionsSkip - height,
		_cardWidth,
		height);
	const auto extend = _shadow.extend();
	setGeometry(card.marginsAdded(extend));
	_scroll->setGeometry(
		extend.left(),
		extend.top() + padding,
		_cardWidth,
		height - 2 * padding);
	_inner->resize(_cardWidth, full);
}

void MentionsPanel::select(int index) {
	if (_shown.empty()) {
		return;
	}
	const auto count = int(_shown.size());
	_selected = (index % count + count) % count;
	const auto top = _selected * st::historyMentionHeight;
	const auto bottom = top + st::historyMentionHeight;
	if (top < _scroll->scrollTop()) {
		_scroll->scrollToY(top);
	} else if (bottom > _scroll->scrollTop() + _scroll->height()) {
		_scroll->scrollToY(bottom - _scroll->height());
	}
	_inner->update();
}

void MentionsPanel::choose(int index) {
	const auto query = FindQuery(_field);
	if (!query || index < 0 || index >= int(_shown.size())) {
		return;
	}
	const auto id = _shown[index];
	// The "@" and what follows become the mention, with a space after it.
	auto cursor = _field->textCursor();
	const auto end = cursor.position();
	cursor.setPosition(query->from);
	cursor.setPosition(end, QTextCursor::KeepAnchor);
	_field->setTextCursor(cursor);
	_field->insertTag(u"@"_q + _session->name(id), Data::MentionUrl(id));
	refresh();
}

bool MentionsPanel::handleKey(not_null<QKeyEvent*> e) {
	const auto modifiers = e->modifiers()
		& ~(Qt::KeypadModifier | Qt::GroupSwitchModifier);
	if (modifiers != Qt::NoModifier) {
		return false;
	}
	switch (e->key()) {
	case Qt::Key_Up:
		select(_selected - 1);
		return true;
	case Qt::Key_Down:
		select(_selected + 1);
		return true;
	case Qt::Key_Enter:
	case Qt::Key_Return:
	case Qt::Key_Tab:
		choose(_selected);
		return true;
	case Qt::Key_Escape:
		if (const auto query = FindQuery(_field)) {
			_dismissedAt = query->from;
		}
		refresh();
		return true;
	}
	return false;
}

void MentionsPanel::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	const auto card = rect().marginsRemoved(_shadow.extend());
	const auto radius = st::historyComposeDockRadius;
	_shadow.paint(p, card, radius);
	Window::Theme::FillRoundedPanel(
		p,
		this,
		card,
		radius,
		st::historyComposeAreaBg);
	Window::Theme::PaintCardOutline(p, card, radius);
}

} // namespace History
