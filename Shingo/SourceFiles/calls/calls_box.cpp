// This file is part of Shingo, a native Signal client.
// Mirrors Telegram Desktop's calls/calls_box_controller.cpp.
#include "calls/calls_box.h"

#include "calls/calls_group_call.h"
#include "calls/calls_instance.h"
#include "calls/calls_link_box.h"
#include "core/core_service.h"
#include "data/data_session.h"
#include "ui/format.h"
#include "ui/layers/generic_box.h"
#include "ui/painter.h"
#include "ui/pill_button.h"
#include "ui/qt_object_factory.h"
#include "ui/userpic.h"
#include "ui/widgets/box_content_divider.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"
#include "ui/wrap/slide_wrap.h"
#include "ui/wrap/vertical_layout.h"
#include "styles/palette.h"
#include "styles/style_calls.h"
#include "styles/style_contacts.h"
#include "styles/style_layers.h"

namespace Calls {
namespace {

constexpr auto kStatusOk = 200;

struct Row {
	// A chat, or a call link's room id.
	QString peerId;
	bool group = false;
	// A call link's call, or with `link` the call link itself.
	bool adhoc = false;
	bool link = false;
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
			.adhoc = call.adhoc,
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

[[nodiscard]] std::vector<Row> LinkRows(
		const std::vector<Data::CallLink> &links) {
	return links | ranges::views::transform([](const Data::CallLink &link) {
		return Row{ .peerId = link.roomId, .adhoc = true, .link = true };
	}) | ranges::to_vector;
}

[[nodiscard]] QString StatusText(const Row &row) {
	if (row.link) {
		return u"Call link"_q;
	}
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
	List(
		QWidget *parent,
		not_null<Data::Session*> session,
		not_null<Instance*> calls);

	void setRows(std::vector<Row> rows);
	[[nodiscard]] rpl::producer<Row> openRequests() const;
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
	[[nodiscard]] QString name(const Row &row) const;
	void paintUserpic(QPainter &p, const Row &row, QRect rect) const;

	const not_null<Data::Session*> _session;
	const not_null<Instance*> _calls;
	std::vector<Row> _rows;
	Hit _over;
	Hit _pressed;
	rpl::event_stream<Row> _openRequests;
	rpl::event_stream<Row> _callRequests;

};

List::List(
	QWidget *parent,
	not_null<Data::Session*> session,
	not_null<Instance*> calls)
: RpWidget(parent)
, _session(session)
, _calls(calls) {
	setMouseTracking(true);
	rpl::merge(
		_session->conversationsChanged(),
		_calls->callLinksChanges()
	) | rpl::on_next([=] {
		update();
	}, lifetime());
}

QString List::name(const Row &row) const {
	if (!row.adhoc) {
		return _session->name(row.peerId);
	} else if (const auto link = _calls->callLink(row.peerId)) {
		return CallLinkTitle(*link);
	}
	return CallLinkTitle({});
}

void List::paintUserpic(QPainter &p, const Row &row, QRect rect) const {
	if (!row.adhoc) {
		Ui::PaintUserpic(
			p,
			rect,
			_session->userpic(row.peerId, rect.width()),
			row.peerId,
			name(row));
		return;
	}
	// Signal shows call links as a round link icon.
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(Qt::NoPen);
	p.setBrush(st::windowBgActive);
	p.drawEllipse(rect);
	st::callLinkUserpicIcon.paintInCenter(p, rect);
}

void List::setRows(std::vector<Row> rows) {
	_rows = std::move(rows);
	_over = _pressed = Hit();
	resizeToWidth(width());
	update();
}

rpl::producer<Row> List::openRequests() const {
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
		paintUserpic(
			p,
			row,
			QRect(st::peerListPhotoPosition + QPoint(0, top), QSize(size, size)));

		const auto action = actionRect(i);
		const auto &position = st::peerListNamePosition;
		const auto available = action.x() - position.x();
		p.setFont(st::semiboldFont);
		p.setPen(st::contactsNameFg);
		p.drawTextLeft(
			position.x(),
			top + position.y(),
			width(),
			st::semiboldFont->elided(name(row), available));

		const auto &status = st::peerListStatusPosition;
		const auto &arrow = row.missed
			? st::callArrowMissed
			: row.incoming
			? st::callArrowIn
			: st::callArrowOut;
		if (!row.link) {
			arrow.paint(
				p,
				status.x() + st::callArrowPosition.x(),
				top + status.y() + st::callArrowPosition.y(),
				width());
		}
		const auto statusLeft = row.link
			? status.x()
			: (status.x()
				+ st::callArrowPosition.x()
				+ arrow.width()
				+ st::callArrowSkip);
		p.setFont(st::normalFont);
		p.setPen((_over.row == i)
			? st::contactsStatusFgOver
			: st::contactsStatusFg);
		p.drawTextLeft(
			statusLeft,
			top + status.y(),
			width(),
			st::normalFont->elided(StatusText(row), action.x() - statusLeft));

		// Call links' calls are video calls, as Signal starts them.
		const auto &button = (row.video || row.adhoc)
			? st::callCameraReDial
			: st::callReDial;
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
		_openRequests.fire_copy(row);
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
		not_null<Instance*> calls,
		Fn<void(QString conversationId)> openChat) {
	box->setTitle(rpl::single(u"Calls"_q));
	box->setWidth(st::boxWideWidth);
	box->setMaxHeight(st::boxMaxListHeight);

	const auto showLink = [=](Data::CallLink link, bool created) {
		box->getDelegate()->show(Box(
			CallLinkBox,
			session,
			calls,
			std::move(link),
			created));
	};
	const auto create = box->addRow(
		object_ptr<Ui::PillButton>(
			box,
			rpl::single(u"Create Call Link"_q),
			st::callLinkCreateButton),
		style::margins());
	const auto icon = Ui::CreateChild<Ui::RpWidget>(create);
	icon->setAttribute(Qt::WA_TransparentForMouseEvents);
	icon->resize(st::callLinkCreateIcon.size());
	icon->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(icon);
		st::callLinkCreateIcon.paint(p, 0, 0, icon->width());
	}, icon->lifetime());
	create->heightValue(
	) | rpl::on_next([=](int height) {
		icon->moveToLeft(
			st::callLinkCreateIconPosition.x(),
			(height - icon->height()) / 2);
	}, icon->lifetime());
	const auto creating = create->lifetime().make_state<bool>(false);
	create->setClickedCallback([=] {
		if (*creating) {
			return;
		}
		*creating = true;
		const auto weak = QPointer<Ui::GenericBox>(box.get());
		calls->createCallLink([=](Instance::LinkResult result) {
			const auto strong = weak.data();
			if (!strong) {
				return;
			}
			*creating = false;
			if (result.status == kStatusOk) {
				showLink(result.link, true);
			} else {
				strong->showToast(u"Couldn't create a call link."_q);
			}
		});
	});
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"Anyone with the link can join the call, even if they "
				"aren't in your chats."_q,
			st::boxDividerLabel),
		st::callLinkCreateAboutPadding);
	box->addRow(object_ptr<Ui::BoxContentDivider>(box), style::margins());

	const auto links = box->addRow(
		object_ptr<Ui::SlideWrap<Ui::VerticalLayout>>(
			box,
			object_ptr<Ui::VerticalLayout>(box)),
		style::margins());
	links->entity()->add(
		object_ptr<Ui::FlatLabel>(
			links->entity(),
			u"Call links"_q,
			st::callsBoxSectionTitle),
		st::callsBoxSectionTitlePadding);
	const auto linkList = links->entity()->add(
		object_ptr<List>(links->entity(), session, calls),
		style::margins());
	links->entity()->add(
		object_ptr<Ui::BoxContentDivider>(links->entity()),
		style::margins());
	const auto refreshLinks = [=] {
		linkList->setRows(LinkRows(calls->callLinks()));
		links->toggle(!calls->callLinks().empty(), anim::type::instant);
	};
	calls->callLinksChanges(
	) | rpl::on_next(refreshLinks, links->lifetime());
	refreshLinks();

	const auto service = session->service();
	const auto list = box->addRow(
		object_ptr<List>(box, session, calls),
		style::margins());
	service->callsLoaded(
	) | rpl::on_next([=](const std::vector<Data::CallRecord> &records) {
		list->setRows(GroupRows(records));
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

	const auto open = [=](const Row &row) {
		if (!row.adhoc) {
			openChat(row.peerId);
			box->closeBox();
		} else if (const auto link = calls->callLink(row.peerId)) {
			showLink(*link, false);
		} else {
			box->showToast(u"This call link isn't in your list anymore."_q);
		}
	};
	const auto call = [=](const Row &row) {
		if (!row.adhoc) {
			calls->startCall(row.peerId, row.video);
			box->closeBox();
		} else if (const auto link = calls->callLink(row.peerId)) {
			calls->joinCallLink(*link);
			box->closeBox();
		}
	};
	for (const auto widget : { linkList, list }) {
		widget->openRequests(
		) | rpl::on_next(open, widget->lifetime());
		widget->callRequests(
		) | rpl::on_next(call, widget->lifetime());
	}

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
