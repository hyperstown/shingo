// This file is part of Shingo, a native Signal client.
#include "history/history_forward_box.h"

#include "data/data_session.h"
#include "ui/layers/generic_box.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/userpic.h"
#include "ui/widgets/fields/input_field.h"

#include "styles/palette.h"
#include "styles/style_history.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"

namespace History {
namespace {

class ChatsList final : public Ui::RpWidget {
public:
	ChatsList(QWidget *parent, not_null<Data::Session*> session);

	void setQuery(const QString &query);
	void chooseFirst();
	[[nodiscard]] rpl::producer<QString> chosen() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	struct Row {
		QString id;
		QString name;
		bool self = false;
	};

	[[nodiscard]] int rowAt(QPoint position) const;
	void updateOver(QPoint position);

	const not_null<Data::Session*> _session;
	std::vector<Row> _all;
	std::vector<Row> _shown;
	int _over = -1;
	int _pressed = -1;
	rpl::event_stream<QString> _chosen;

};

ChatsList::ChatsList(QWidget *parent, not_null<Data::Session*> session)
: RpWidget(parent)
, _session(session) {
	setMouseTracking(true);
	auto contacts = std::vector<Row>();
	for (const auto &conversation : _session->conversations()) {
		if (conversation.left) {
			continue;
		}
		auto row = Row{
			.id = conversation.id,
			.name = conversation.title,
			.self = _session->isSelf(conversation.id),
		};
		// Chats come newest first; contacts we never talked to after them.
		if (conversation.lastActivity || row.self) {
			_all.push_back(std::move(row));
		} else {
			contacts.push_back(std::move(row));
		}
	}
	ranges::sort(contacts, [](const Row &a, const Row &b) {
		return a.name.compare(b.name, Qt::CaseInsensitive) < 0;
	});
	_all.insert(end(_all), begin(contacts), end(contacts));
	setQuery(QString());
}

void ChatsList::setQuery(const QString &query) {
	const auto words = query.simplified().split(' ', Qt::SkipEmptyParts);
	_shown.clear();
	for (const auto &row : _all) {
		const auto matches = ranges::all_of(words, [&](const QString &word) {
			return row.name.contains(word, Qt::CaseInsensitive);
		});
		if (matches) {
			_shown.push_back(row);
		}
	}
	_over = _pressed = -1;
	resizeToWidth(width());
	update();
}

void ChatsList::chooseFirst() {
	if (!_shown.empty()) {
		_chosen.fire_copy(_shown.front().id);
	}
}

rpl::producer<QString> ChatsList::chosen() const {
	return _chosen.events();
}

int ChatsList::resizeGetHeight(int newWidth) {
	return _shown.empty()
		? st::historyForwardEmptyHeight
		: int(_shown.size()) * st::historyForwardRowHeight;
}

void ChatsList::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	const auto clip = e->rect();
	p.fillRect(clip, st::boxBg);
	if (_shown.empty()) {
		p.setFont(st::normalFont);
		p.setPen(st::windowSubTextFg);
		p.drawText(rect(), u"No chats found"_q, QTextOption(Qt::AlignCenter));
		return;
	}
	const auto height = st::historyForwardRowHeight;
	const auto from = std::max(clip.top() / height, 0);
	const auto till = std::min(clip.bottom() / height + 1, int(_shown.size()));
	const auto size = st::historyForwardPhotoSize;
	for (auto i = from; i < till; ++i) {
		const auto &row = _shown[i];
		const auto top = i * height;
		if (i == _over) {
			p.fillRect(0, top, width(), height, st::windowBgOver);
		}
		const auto photo = QRect(
			st::historyForwardPhotoLeft,
			top + (height - size) / 2,
			size,
			size);
		if (row.self) {
			Ui::PaintNotesUserpic(p, photo);
		} else {
			Ui::PaintUserpic(
				p,
				photo,
				_session->userpic(row.id, size),
				row.id,
				row.name);
		}
		const auto left = st::historyForwardNameLeft;
		const auto available = width() - left - st::historyForwardPhotoLeft;
		p.setFont(st::semiboldFont);
		p.setPen(st::windowBoldFg);
		p.drawText(
			QRect(left, top, available, height),
			Qt::AlignLeft | Qt::AlignVCenter,
			st::semiboldFont->elided(row.name, available));
	}
}

int ChatsList::rowAt(QPoint position) const {
	if (!rect().contains(position)) {
		return -1;
	}
	const auto index = position.y() / st::historyForwardRowHeight;
	return (index < int(_shown.size())) ? index : -1;
}

void ChatsList::updateOver(QPoint position) {
	const auto over = rowAt(position);
	if (_over != over) {
		_over = over;
		setCursor((_over >= 0) ? style::cur_pointer : style::cur_default);
		update();
	}
}

void ChatsList::mouseMoveEvent(QMouseEvent *e) {
	updateOver(e->pos());
}

void ChatsList::mousePressEvent(QMouseEvent *e) {
	updateOver(e->pos());
	if (e->button() == Qt::LeftButton) {
		_pressed = _over;
	}
}

void ChatsList::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, -1);
	updateOver(e->pos());
	if (pressed >= 0 && pressed == _over && e->button() == Qt::LeftButton) {
		_chosen.fire_copy(_shown[pressed].id);
	}
}

void ChatsList::leaveEventHook(QEvent *e) {
	updateOver(QPoint(-1, -1));
}

} // namespace

void ForwardBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		Fn<void(QString conversationId)> chosen) {
	box->setTitle(rpl::single(u"Forward to…"_q));
	box->setWidth(st::boxWideWidth);
	box->setMaxHeight(st::boxMaxListHeight);

	const auto search = box->setPinnedToTopContent(
		object_ptr<Ui::RpWidget>(box));
	search->resize(st::boxWideWidth, st::historyForwardSearchHeight);
	const auto field = Ui::CreateChild<Ui::InputField>(
		search,
		st::defaultMultiSelectSearchField,
		rpl::single(u"Search"_q));
	search->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(search);
		p.fillRect(search->rect(), st::boxSearchBg);
		st::historyForwardSearchIcon.paint(
			p,
			st::historyForwardSearchIconPosition,
			search->width());
	}, search->lifetime());
	search->widthValue(
	) | rpl::on_next([=](int width) {
		const auto left = st::historyForwardSearchFieldLeft;
		field->resizeToWidth(width - left - st::historyForwardPhotoLeft);
		field->moveToLeft(
			left,
			(st::historyForwardSearchHeight - field->height()) / 2);
	}, search->lifetime());

	const auto list = box->addRow(
		object_ptr<ChatsList>(box, session),
		style::margins());
	field->changes(
	) | rpl::on_next([=] {
		list->setQuery(field->getLastText());
	}, field->lifetime());
	field->submits(
	) | rpl::on_next([=] {
		list->chooseFirst();
	}, field->lifetime());
	list->chosen(
	) | rpl::on_next([=](const QString &id) {
		chosen(id);
		box->closeBox();
	}, list->lifetime());

	box->setFocusCallback([=] {
		field->setFocus();
	});
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

} // namespace History
