// This file is part of Shingo, a native Signal client.
#include "contacts/contacts_list.h"

#include "data/data_session.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/userpic.h"
#include "styles/palette.h"
#include "styles/style_contacts.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"

namespace Contacts {

PeerList::PeerList(
	QWidget *parent,
	not_null<Data::Session*> session,
	std::vector<PeerRow> rows,
	Mode mode,
	QString empty)
: RpWidget(parent)
, _session(session)
, _all(std::move(rows))
, _mode(mode)
, _empty(std::move(empty)) {
	setMouseTracking(true);
	setQuery(QString());
}

void PeerList::setQuery(const QString &query) {
	const auto words = query.simplified().split(' ', Qt::SkipEmptyParts);
	_shown.clear();
	for (const auto &row : _all) {
		const auto matches = ranges::all_of(words, [&](const QString &word) {
			return row.name.contains(word, Qt::CaseInsensitive)
				|| row.status.contains(word, Qt::CaseInsensitive);
		});
		if (matches) {
			_shown.push_back(&row);
		}
	}
	_over = _pressed = -1;
	resizeToWidth(width());
	update();
}

void PeerList::chooseFirst() {
	if (!_shown.empty()) {
		choose(*_shown.front());
	}
}

void PeerList::choose(const PeerRow &row) {
	if (_mode == Mode::Single) {
		_chosen.fire_copy(row.id);
		return;
	}
	const auto i = ranges::find(_checked, row.id);
	if (i != end(_checked)) {
		_checked.erase(i);
	} else {
		_checked.push_back(row.id);
	}
	_checkedCount = int(_checked.size());
	update();
}

rpl::producer<QString> PeerList::chosen() const {
	return _chosen.events();
}

const std::vector<QString> &PeerList::checked() const {
	return _checked;
}

rpl::producer<int> PeerList::checkedCountValue() const {
	return _checkedCount.value();
}

int PeerList::resizeGetHeight(int newWidth) {
	const auto &padding = st::peerListPadding;
	return _shown.empty()
		? st::peerListEmptyHeight
		: (padding.top()
			+ int(_shown.size()) * st::peerListRowHeight
			+ padding.bottom());
}

void PeerList::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto clip = e->rect();
	p.fillRect(clip, st::boxBg);
	if (_shown.empty()) {
		p.setFont(st::normalFont);
		p.setPen(st::windowSubTextFg);
		p.drawText(rect(), _empty, QTextOption(Qt::AlignCenter));
		return;
	}
	const auto height = st::peerListRowHeight;
	const auto skip = st::peerListPadding.top();
	const auto from = std::max((clip.top() - skip) / height, 0);
	const auto till = std::min(
		(clip.bottom() - skip) / height + 1,
		int(_shown.size()));
	for (auto i = from; i < till; ++i) {
		const auto &row = *_shown[i];
		const auto top = skip + i * height;
		if (i == _over) {
			p.fillRect(0, top, width(), height, st::contactsBgOver);
		}
		const auto checked = ranges::contains(_checked, row.id);
		paintPhoto(p, row, top, checked);

		const auto &name = st::peerListNamePosition;
		const auto available = width() - name.x() - st::peerListNameRight;
		p.setFont(st::semiboldFont);
		p.setPen(st::contactsNameFg);
		const auto text = row.status.isEmpty()
			? QRect(name.x(), top, available, height)
			: QRect(name.x(), top + name.y(), available, st::semiboldFont->height);
		p.drawText(
			text,
			Qt::AlignLeft | (row.status.isEmpty() ? Qt::AlignVCenter : Qt::AlignTop),
			st::semiboldFont->elided(row.name, available));
		if (!row.status.isEmpty()) {
			const auto &status = st::peerListStatusPosition;
			p.setFont(st::normalFont);
			p.setPen((i == _over)
				? st::contactsStatusFgOver
				: st::contactsStatusFg);
			p.drawTextLeft(
				status.x(),
				top + status.y(),
				width(),
				st::normalFont->elided(row.status, available));
		}
	}
}

void PeerList::paintPhoto(
		QPainter &p,
		const PeerRow &row,
		int top,
		bool checked) {
	const auto size = st::peerListPhotoSize;
	const auto outer = QRect(
		st::peerListPhotoPosition.x(),
		top + st::peerListPhotoPosition.y(),
		size,
		size);
	const auto inner = checked ? st::peerListCheckedPhotoSize : size;
	const auto photo = QRect(
		outer.x() + (size - inner) / 2,
		outer.y() + (size - inner) / 2,
		inner,
		inner);
	if (row.self) {
		Ui::PaintNotesUserpic(p, photo);
	} else {
		Ui::PaintUserpic(
			p,
			photo,
			_session->userpic(row.id, inner),
			row.id,
			row.name);
	}
	if (!checked) {
		return;
	}
	auto hq = PainterHighQualityEnabler(p);
	const auto ring = st::peerListCheckRingWidth;
	p.setPen(QPen(st::windowBgActive, ring));
	p.setBrush(Qt::NoBrush);
	p.drawEllipse(QRectF(outer).marginsRemoved(
		QMarginsF(ring / 2., ring / 2., ring / 2., ring / 2.)));

	const auto check = st::peerListCheckSize;
	const auto border = st::peerListCheckBorder;
	const auto circle = QRect(
		outer.x() + outer.width() - check + border,
		outer.y() + outer.height() - check + border,
		check,
		check);
	p.setPen(QPen(st::boxBg, border));
	p.setBrush(st::overviewCheckBgActive);
	p.drawEllipse(circle);
	st::peerListCheckIcon.paint(p, circle.topLeft(), width());
}

int PeerList::rowAt(QPoint position) const {
	if (!rect().contains(position)) {
		return -1;
	}
	const auto index = (position.y() - st::peerListPadding.top())
		/ st::peerListRowHeight;
	return (position.y() >= st::peerListPadding.top()
		&& index < int(_shown.size())) ? index : -1;
}

void PeerList::updateOver(QPoint position) {
	const auto over = rowAt(position);
	if (_over != over) {
		_over = over;
		setCursor((_over >= 0) ? style::cur_pointer : style::cur_default);
		update();
	}
}

void PeerList::mouseMoveEvent(QMouseEvent *e) {
	updateOver(e->pos());
}

void PeerList::mousePressEvent(QMouseEvent *e) {
	updateOver(e->pos());
	if (e->button() == Qt::LeftButton) {
		_pressed = _over;
	}
}

void PeerList::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, -1);
	updateOver(e->pos());
	if (pressed >= 0 && pressed == _over && e->button() == Qt::LeftButton) {
		choose(*_shown[pressed]);
	}
}

void PeerList::leaveEventHook(QEvent *e) {
	updateOver(QPoint(-1, -1));
}

not_null<Ui::InputField*> AddSearchField(not_null<Ui::GenericBox*> box) {
	const auto search = box->setPinnedToTopContent(
		object_ptr<Ui::RpWidget>(box));
	search->resize(st::boxWideWidth, st::peerListSearchHeight);
	const auto field = Ui::CreateChild<Ui::InputField>(
		search,
		st::defaultMultiSelectSearchField,
		rpl::single(u"Search"_q));
	search->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(search);
		p.fillRect(search->rect(), st::boxSearchBg);
		st::peerListSearchIcon.paint(
			p,
			st::peerListSearchIconPosition,
			search->width());
	}, search->lifetime());
	search->widthValue(
	) | rpl::on_next([=](int width) {
		const auto left = st::peerListSearchFieldLeft;
		field->resizeToWidth(width - left - st::peerListNameRight);
		field->moveToLeft(
			left,
			(st::peerListSearchHeight - field->height()) / 2);
	}, search->lifetime());
	box->setFocusCallback([=] {
		field->setFocus();
	});
	return field;
}

std::vector<PeerRow> ContactRows(not_null<Data::Session*> session) {
	auto result = std::vector<PeerRow>();
	for (const auto &conversation : session->conversations()) {
		if (conversation.contact && !session->isSelf(conversation.id)) {
			result.push_back({
				.id = conversation.id,
				.name = conversation.title,
				.status = conversation.phone,
			});
		}
	}
	ranges::sort(result, [](const PeerRow &a, const PeerRow &b) {
		return a.name.compare(b.name, Qt::CaseInsensitive) < 0;
	});
	return result;
}

} // namespace Contacts
