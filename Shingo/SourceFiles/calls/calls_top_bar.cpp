// This file is part of Shingo, a native Signal client.
// Mirrors Telegram Desktop's calls/calls_top_bar.cpp.
#include "calls/calls_top_bar.h"

#include "calls/calls_call.h"
#include "calls/calls_group_call.h"
#include "data/data_session.h"
#include "ui/abstract_button.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"
#include "styles/palette.h"
#include "styles/style_calls.h"

namespace Calls {

TopBar::TopBar(
	QWidget *parent,
	not_null<Data::Session*> session,
	not_null<Call*> call)
: TopBar(parent, session, Source{
	.peerId = call->peerId(),
	.muted = [=] { return call->muted(); },
	.mutedValue = call->mutedValue(),
	.setMuted = [=](bool muted) { call->setMuted(muted); },
	.hangup = [=] { call->hangup(); },
	.startedAt = [=] {
		return (call->state() == Call::State::Established)
			? call->establishedAt()
			: crl::time(0);
	},
	.stateChanges = call->stateValue() | rpl::to_empty,
}) {
}

TopBar::TopBar(
	QWidget *parent,
	not_null<Data::Session*> session,
	not_null<GroupCall*> call)
: TopBar(parent, session, Source{
	.peerId = call->conversationId(),
	.group = true,
	.title = [=] {
		const auto link = call->callLink();
		return link ? CallLinkTitle(*link) : QString();
	},
	.titleChanges = call->callLinkChanges(),
	.muted = [=] { return call->muted(); },
	.mutedValue = call->mutedValue(),
	.setMuted = [=](bool muted) { call->setMuted(muted); },
	.hangup = [=] { call->leave(); },
	.startedAt = [=] {
		return (call->state() == GroupCall::State::Joined)
			? call->joinedAt()
			: crl::time(0);
	},
	.stateChanges = call->stateValue() | rpl::to_empty,
}) {
}

TopBar::TopBar(
	QWidget *parent,
	not_null<Data::Session*> session,
	Source source)
: RpWidget(parent)
, _source(std::move(source))
, _mute(Ui::CreateChild<Ui::IconButton>(this, st::callBarMuteToggle))
, _duration(Ui::CreateChild<Ui::FlatLabel>(this, st::callBarLabel))
, _info(Ui::CreateChild<Ui::AbstractButton>(this))
, _name(Ui::CreateChild<Ui::FlatLabel>(
	this,
	st::callBarInfoLabel))
, _hangup(Ui::CreateChild<Ui::IconButton>(this, st::callBarHangup))
, _durationTimer([=] { updateDuration(); }) {
	resize(width(), st::callBarHeight);
	_name->setAttribute(Qt::WA_TransparentForMouseEvents);
	_duration->setAttribute(Qt::WA_TransparentForMouseEvents);
	_info->lower();

	_mute->setClickedCallback([=] {
		_source.setMuted(!_source.muted());
	});
	_hangup->setClickedCallback([=] {
		_source.hangup();
	});
	std::move(
		_source.mutedValue
	) | rpl::on_next([=](bool muted) {
		_mute->setIconOverride(
			muted ? &st::callBarUnmuteIcon : nullptr,
			muted ? &st::callBarUnmuteIcon : nullptr);
		update();
	}, lifetime());
	std::move(
		_source.stateChanges
	) | rpl::on_next([=] {
		if (_source.startedAt()) {
			_durationTimer.callEach(1000);
		} else {
			_durationTimer.cancel();
		}
		updateDuration();
	}, lifetime());
	const auto refreshName = [=] {
		const auto title = _source.title ? _source.title() : QString();
		_name->setText(title.isEmpty()
			? session->name(_source.peerId)
			: title);
		updateControlsGeometry();
	};
	rpl::merge(
		session->conversationsChanged(),
		std::move(_source.titleChanges)
	) | rpl::on_next(refreshName, lifetime());
	refreshName();

	paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = QPainter(this);
		paint(p, clip);
	}, lifetime());
	widthValue(
	) | rpl::on_next([=] {
		updateControlsGeometry();
	}, lifetime());
}

// Telegram fills 1:1 calls' bar plainly and group calls' with its live
// gradient, green while we talk and blue while muted.
void TopBar::paint(QPainter &p, QRect clip) {
	const auto muted = _source.muted();
	if (!_source.group) {
		p.fillRect(clip, muted ? st::callBarBgMuted : st::callBarBg);
		return;
	}
	auto gradient = QLinearGradient(0, 0, width(), 0);
	gradient.setColorAt(0., muted
		? st::groupCallMuted1->c
		: st::groupCallLive1->c);
	gradient.setColorAt(1., muted
		? st::groupCallMuted2->c
		: st::groupCallLive2->c);
	p.fillRect(clip, gradient);
}

rpl::producer<> TopBar::panelRequests() const {
	return _info->clicks() | rpl::to_empty;
}

void TopBar::updateDuration() {
	const auto since = _source.startedAt();
	if (!since) {
		_duration->setText(QString());
	} else {
		const auto seconds = int((crl::now() - since) / 1000);
		const auto two = [](int value) {
			return QString::number(value).rightJustified(2, QChar('0'));
		};
		_duration->setText((seconds >= 3600)
			? u"%1:%2:%3"_q.arg(seconds / 3600).arg(
				two((seconds % 3600) / 60),
				two(seconds % 60))
			: u"%1:%2"_q.arg(seconds / 60).arg(two(seconds % 60)));
	}
	updateControlsGeometry();
}

void TopBar::updateControlsGeometry() {
	auto left = 0;
	_mute->moveToLeft(left, 0);
	left += _mute->width();
	_duration->resizeToWidth(_duration->textMaxWidth());
	_duration->moveToLeft(left, st::callBarLabelTop);
	if (_duration->textMaxWidth()) {
		left += _duration->width() + st::callBarSkip;
	}
	const auto right = st::callBarRightSkip + _hangup->width();
	_hangup->moveToRight(st::callBarRightSkip, 0);
	_info->setGeometry(
		_mute->width(),
		0,
		width() - _mute->width() - right,
		height());
	const auto padding = std::max(left, right);
	auto nameWidth = _name->textMaxWidth();
	auto nameLeft = (width() - nameWidth) / 2;
	if (nameLeft < padding) {
		nameLeft = left;
		nameWidth = std::max(width() - left - right, 1);
	}
	_name->resizeToWidth(nameWidth);
	_name->moveToLeft(nameLeft, st::callBarLabelTop);
}

} // namespace Calls
