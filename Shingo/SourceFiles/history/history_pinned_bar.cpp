// This file is part of Shingo, a native Signal client.
#include "history/history_pinned_bar.h"

#include "data/data_session.h"
#include "data/data_text.h"
#include "ui/layers/generic_box.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/checkbox.h"
#include "ui/widgets/labels.h"
#include "window/window_theme.h"
#include "styles/palette.h"
#include "styles/style_history.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"

namespace History {
namespace {

constexpr auto kDay = 24 * 60 * 60;

} // namespace

void PinMessageBox(
		not_null<Ui::GenericBox*> box,
		bool replacesOldest,
		Fn<void(int seconds)> pin) {
	box->setTitle(rpl::single(u"Pin message for\u2026"_q));
	if (replacesOldest) {
		box->addRow(
			object_ptr<Ui::FlatLabel>(
				box,
				u"Pinning this message will replace the oldest one."_q,
				st::boxLabel),
			st::boxPadding);
	}
	const auto options = std::vector<std::pair<QString, int>>{
		{ u"24 hours"_q, kDay },
		{ u"7 days"_q, 7 * kDay },
		{ u"30 days"_q, 30 * kDay },
		{ u"Forever"_q, 0 },
	};
	const auto group = std::make_shared<Ui::RadiobuttonGroup>(0);
	for (auto i = 0; i != int(options.size()); ++i) {
		box->addRow(
			object_ptr<Ui::Radiobutton>(
				box,
				group,
				i,
				options[i].first,
				st::defaultBoxCheckbox),
			st::historyPinOptionPadding);
	}
	box->addButton(rpl::single(u"Pin"_q), [=] {
		const auto seconds = options[group->current()].second;
		box->closeBox();
		pin(seconds);
	});
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

QString PinPreview(
		not_null<Data::Session*> session,
		const Data::Message &message) {
	using Kind = Data::AttachmentKind;
	if (message.deleted) {
		return u"This message was deleted."_q;
	} else if (message.viewOnce) {
		return u"View-once media"_q;
	} else if (const auto &poll = message.poll) {
		return u"Poll: "_q + poll->question;
	} else if (const auto &contact = message.contact) {
		return u"Contact: "_q + contact->name;
	} else if (!message.body.isEmpty()) {
		return Data::PlainText(
			session,
			Data::MessageText(message),
			true).simplified();
	} else if (message.attachments.empty()) {
		return QString();
	}
	const auto &attachment = message.attachments.front();
	switch (attachment.kind) {
	case Kind::Image: return u"Photo"_q;
	case Kind::Video: return u"Video"_q;
	case Kind::Gif: return u"GIF"_q;
	case Kind::Sticker: return u"Sticker"_q;
	case Kind::Voice: return u"Voice message"_q;
	case Kind::Audio: return u"Audio"_q;
	default: return attachment.fileName.isEmpty()
		? u"File"_q
		: attachment.fileName;
	}
}

PinnedBar::PinnedBar(QWidget *parent, not_null<Data::Session*> session)
: AbstractButton(parent)
, _session(session)
, _unpin(Ui::CreateChild<Ui::IconButton>(this, st::historyReplyCancel)) {
	resize(width(), st::historyPinnedBarHeight);
	setClickedCallback([=] {
		if (_pins.empty()) {
			return;
		}
		_jumpRequests.fire_copy(_pins[_index].message.id);
		_index = (_index + 1) % int(_pins.size());
		update();
	});
	_unpin->setClickedCallback([=] {
		if (!_pins.empty()) {
			_unpinRequests.fire_copy(_pins[_index].message);
		}
	});
}

void PinnedBar::setPins(std::vector<Data::PinnedMessage> pins) {
	const auto shown = _pins.empty() ? 0 : _pins[_index].message.id;
	_pins = std::move(pins);
	// The same pin stays in view when others come or go.
	const auto i = ranges::find(
		_pins,
		shown,
		[](const Data::PinnedMessage &pin) { return pin.message.id; });
	_index = (i != end(_pins)) ? int(i - begin(_pins)) : 0;
	update();
}

void PinnedBar::setCanUnpin(bool can) {
	_unpin->setVisible(can);
	update();
}

bool PinnedBar::empty() const {
	return _pins.empty();
}

rpl::producer<int64> PinnedBar::jumpRequests() const {
	return _jumpRequests.events();
}

rpl::producer<Data::Message> PinnedBar::unpinRequests() const {
	return _unpinRequests.events();
}

void PinnedBar::resizeEvent(QResizeEvent *e) {
	_unpin->moveToRight(0, (height() - _unpin->height()) / 2);
}

void PinnedBar::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	Window::Theme::FillPanel(p, this, e->rect(), st::topBarBg);
	if (isOver()) {
		p.fillRect(rect(), st::windowBgOver);
	}
	p.fillRect(0, height() - st::lineWidth, width(), st::lineWidth, st::shadowFg);
	if (_pins.empty()) {
		return;
	}
	const auto &padding = st::historyPinnedBarPadding;
	const auto count = int(_pins.size());

	// A part of the line for each pin, the one shown brighter.
	const auto lineTop = padding.top();
	const auto lineHeight = height() - padding.top() - padding.bottom();
	const auto skip = st::historyPinnedLineSkip;
	const auto part = (lineHeight - (count - 1) * skip) / float64(count);
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		for (auto i = 0; i != count; ++i) {
			auto color = st::windowActiveTextFg->c;
			if (i != _index) {
				color.setAlphaF(st::historyPinnedLineInactiveOpacity);
			}
			p.setBrush(color);
			const auto radius = st::historyPinnedLineWidth / 2.;
			p.drawRoundedRect(
				QRectF(
					st::historyPinnedLineLeft,
					lineTop + i * (part + skip),
					st::historyPinnedLineWidth,
					part),
				radius,
				radius);
		}
	}

	const auto left = padding.left();
	const auto right = _unpin->isHidden() ? padding.right() : _unpin->width();
	const auto available = std::max(width() - left - right, 1);
	// Telegram counts pins from the oldest.
	const auto title = (count == 1)
		? u"Pinned message"_q
		: u"Pinned message #%1"_q.arg(count - _index);
	p.setFont(st::semiboldFont);
	p.setPen(st::windowActiveTextFg);
	p.drawTextLeft(
		left,
		st::historyPinnedTitleTop,
		width(),
		st::semiboldFont->elided(title, available));
	p.setFont(st::normalFont);
	p.setPen(st::windowFg);
	p.drawTextLeft(
		left,
		st::historyPinnedTextTop,
		width(),
		st::normalFont->elided(
			PinPreview(_session, _pins[_index].message),
			available));
}

} // namespace History
