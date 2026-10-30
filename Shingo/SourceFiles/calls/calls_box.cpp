// This file is part of Shingo, a native Signal client.
// Mirrors Telegram Desktop's calls/calls_box_controller.cpp.
#include "calls/calls_box.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "ui/format.h"
#include "ui/layers/generic_box.h"
#include "ui/painter.h"
#include "ui/userpic.h"
#include "ui/widgets/labels.h"
#include "styles/palette.h"
#include "styles/style_calls.h"
#include "styles/style_contacts.h"
#include "styles/style_layers.h"

namespace Calls {
namespace {

struct Row {
	QString peerId;
	bool group = false;
	bool video = false;
	bool incoming = false;
	bool missed = false;
	uint64 timestamp = 0;
	// Calls grouped into this row, like Telegram's "(2) 12:34".
	int count = 1;
};

[[nodiscard]] std::vector<Row> GroupRows(
		const std::vector<Data::CallRecord> &calls) {
	using Status = Data::CallItem::Status;
	auto result = std::vector<Row>();
	for (const auto &record : calls) {
		const auto &call = record.call;
		auto row = Row{
			.peerId = record.peerId,
			.group = call.group,
			.video = call.video,
			.incoming = call.incoming,
			.missed = call.incoming
				&& (call.status == Status::Missed
					|| call.status == Status::Declined),
			.timestamp = record.timestamp,
		};
		if (!result.empty()) {
			auto &last = result.back();
			if (last.peerId == row.peerId
				&& last.incoming == row.incoming
				&& last.missed == row.missed
				&& (Ui::TimestampDate(last.timestamp)
					== Ui::TimestampDate(row.timestamp))) {
				++last.count;
				continue;
			}
		}
		result.push_back(row);
	}
	return result;
}

[[nodiscard]] QString StatusText(const Row &row) {
	const auto time = Ui::FormatTime(row.timestamp);
	const auto date = Ui::TimestampDate(row.timestamp);
	const auto today = QDate::currentDate();
	const auto text = (date == today)
		? time
		: (date == today.addDays(-1))
		? u"yesterday at %1"_q.arg(time)
		: u"%1 at %2"_q.arg(QLocale().toString(date, u"d MMMM"_q), time);
	return (row.count > 1)
		? u"(%1) %2"_q.arg(row.count).arg(text)
		: text;
}

class List final : public Ui::RpWidget {
public:
	List(QWidget *parent, not_null<Data::Session*> session);

	void setRows(std::vector<Row> rows);
	[[nodiscard]] rpl::producer<QString> openRequests() const;
	[[nodiscard]] rpl::producer<Row> callRequests() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	struct Hit {
		int row = -1;
		bool action = false;

		friend inline bool operator==(const Hit &, const Hit &) = default;
	};
	[[nodiscard]] Hit hitTest(QPoint position) const;
	[[nodiscard]] QRect actionRect(int row) const;

	const not_null<Data::Session*> _session;
	std::vector<Row> _rows;
	Hit _over;
	Hit _pressed;
	rpl::event_stream<QString> _openRequests;
	rpl::event_stream<Row> _callRequests;

};

List::List(QWidget *parent, not_null<Data::Session*> session)
: RpWidget(parent)
, _session(session) {
	setMouseTracking(true);
	_session->conversationsChanged(
	) | rpl::on_next([=] {
		update();
	}, lifetime());
}

void List::setRows(std::vector<Row> rows) {
	_rows = std::move(rows);
	_over = _pressed = Hit();
	resizeToWidth(width());
	update();
}

rpl::producer<QString> List::openRequests() const {
	return _openRequests.events();
}

rpl::producer<Row> List::callRequests() const {
	return _callRequests.events();
}

int List::resizeGetHeight(int newWidth) {
	return _rows.empty()
		? st::peerListEmptyHeight
		: (st::peerListPadding.top()
			+ int(_rows.size()) * st::peerListRowHeight
			+ st::peerListPadding.bottom());
}

QRect List::actionRect(int row) const {
	return QRect(
		width() - st::callReDialRight - st::callReDial.width,
		st::peerListPadding.top() + row * st::peerListRowHeight,
		st::callReDial.width,
		st::peerListRowHeight);
}

auto List::hitTest(QPoint position) const -> Hit {
	const auto index = (position.y() - st::peerListPadding.top())
		/ st::peerListRowHeight;
	if (position.y() < st::peerListPadding.top()
		|| index < 0
		|| index >= int(_rows.size())) {
		return {};
	}
	return { index, actionRect(index).contains(position) };
}

void List::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto clip = e->rect();
	p.fillRect(clip, st::boxBg);
	if (_rows.empty()) {
		p.setFont(st::normalFont);
		p.setPen(st::windowSubTextFg);
		p.drawText(
			rect(),
			u"You haven't made any calls yet."_q,
			QTextOption(Qt::AlignCenter));
		return;
	}
	const auto height = st::peerListRowHeight;
	const auto skip = st::peerListPadding.top();
	const auto from = std::max((clip.top() - skip) / height, 0);
	const auto till = std::min(
		(clip.bottom() - skip) / height + 1,
		int(_rows.size()));
	for (auto i = from; i < till; ++i) {
		const auto &row = _rows[i];
		const auto top = skip + i * height;
		if (_over.row == i) {
			p.fillRect(0, top, width(), height, st::contactsBgOver);
		}
		const auto size = st::peerListPhotoSize;
		Ui::PaintUserpic(
			p,
			QRect(st::peerListPhotoPosition + QPoint(0, top), QSize(size, size)),
			_session->userpic(row.peerId, size),
			row.peerId,
			_session->name(row.peerId));

		const auto action = actionRect(i);
		const auto &name = st::peerListNamePosition;
		const auto available = action.x() - name.x();
		p.setFont(st::semiboldFont);
		p.setPen(st::contactsNameFg);
		p.drawTextLeft(
			name.x(),
			top + name.y(),
			width(),
			st::semiboldFont->elided(_session->name(row.peerId), available));

		const auto &arrow = row.missed
			? st::callArrowMissed
			: row.incoming
			? st::callArrowIn
			: st::callArrowOut;
		const auto &status = st::peerListStatusPosition;
		arrow.paint(
			p,
			status.x() + st::callArrowPosition.x(),
			top + status.y() + st::callArrowPosition.y(),
			width());
		const auto statusLeft = status.x()
			+ st::callArrowPosition.x()
			+ arrow.width()
			+ st::callArrowSkip;
		p.setFont(st::normalFont);
		p.setPen((_over.row == i)
			? st::contactsStatusFgOver
			: st::contactsStatusFg);
		p.drawTextLeft(
			statusLeft,
			top + status.y(),
			width(),
			st::normalFont->elided(StatusText(row), action.x() - statusLeft));

		const auto &button = row.video ? st::callCameraReDial : st::callReDial;
		const auto over = (_over == Hit{ i, true });
		(over ? button.iconOver : button.icon).paintInCenter(p, action);
	}
}

void List::mouseMoveEvent(QMouseEvent *e) {
	const auto over = hitTest(e->pos());
	if (_over != over) {
		_over = over;
		setCursor((over.row >= 0) ? style::cur_pointer : style::cur_default);
		update();
	}
}

void List::mousePressEvent(QMouseEvent *e) {
	if (e->button() == Qt::LeftButton) {
		_pressed = hitTest(e->pos());
	}
}

void List::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, Hit());
	if (e->button() != Qt::LeftButton
		|| pressed.row < 0
		|| pressed != hitTest(e->pos())) {
		return;
	}
	const auto row = _rows[pressed.row];
	if (pressed.action && !row.group) {
		_callRequests.fire_copy(row);
	} else {
		_openRequests.fire_copy(row.peerId);
	}
}

void List::leaveEventHook(QEvent *e) {
	if (_over != Hit()) {
		_over = Hit();
		setCursor(style::cur_default);
		update();
	}
}

} // namespace

void CallsBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		Fn<void(QString conversationId)> openChat,
		Fn<void(QString conversationId, bool video)> call) {
	box->setTitle(rpl::single(u"Calls"_q));
	box->setWidth(st::boxWideWidth);
	box->setMaxHeight(st::boxMaxListHeight);

	const auto service = session->service();
	const auto list = box->addRow(
		object_ptr<List>(box, session),
		style::margins());
	service->callsLoaded(
	) | rpl::on_next([=](const std::vector<Data::CallRecord> &calls) {
		list->setRows(GroupRows(calls));
	}, list->lifetime());
	// Calls that come or change while it's open show too.
	rpl::merge(
		service->messageAdded(),
		service->messageUpdated()
	) | rpl::filter([](const Data::Message &message) {
		return message.call.has_value();
	}) | rpl::to_empty | rpl::on_next([=] {
		service->loadCalls();
	}, list->lifetime());
	service->loadCalls();

	list->openRequests(
	) | rpl::on_next([=](const QString &id) {
		openChat(id);
		box->closeBox();
	}, list->lifetime());
	list->callRequests(
	) | rpl::on_next([=](const Row &row) {
		call(row.peerId, row.video);
		box->closeBox();
	}, list->lifetime());

	box->addLeftButton(rpl::single(u"Clear All"_q), [=] {
		box->getDelegate()->show(Box([=](not_null<Ui::GenericBox*> confirm) {
			confirm->addRow(object_ptr<Ui::FlatLabel>(
				confirm,
				u"Are you sure you want to completely clear your calls "
					"log? It's cleared on your other devices too."_q,
				st::boxLabel));
			confirm->addButton(rpl::single(u"Clear"_q), [=] {
				service->clearCallHistory();
				confirm->closeBox();
			}, st::attentionBoxButton);
			confirm->addButton(rpl::single(u"Cancel"_q), [=] {
				confirm->closeBox();
			});
		}));
	}, st::attentionBoxButton);
	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

} // namespace Calls
