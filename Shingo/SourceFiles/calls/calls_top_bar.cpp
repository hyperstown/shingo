// This file is part of Shingo, a native Signal client.
// Mirrors Telegram Desktop's calls/calls_top_bar.cpp for 1:1 calls.
#include "calls/calls_top_bar.h"

#include "calls/calls_call.h"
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
: RpWidget(parent)
, _call(call)
, _mute(Ui::CreateChild<Ui::IconButton>(this, st::callBarMuteToggle))
, _duration(Ui::CreateChild<Ui::FlatLabel>(this, st::callBarLabel))
, _info(Ui::CreateChild<Ui::AbstractButton>(this))
, _name(Ui::CreateChild<Ui::FlatLabel>(
	this,
	session->name(call->peerId()),
	st::callBarInfoLabel))
, _hangup(Ui::CreateChild<Ui::IconButton>(this, st::callBarHangup))
, _durationTimer([=] { updateDuration(); }) {
	resize(width(), st::callBarHeight);
	_name->setAttribute(Qt::WA_TransparentForMouseEvents);
	_duration->setAttribute(Qt::WA_TransparentForMouseEvents);
	_info->lower();

	_mute->setClickedCallback([=] {
		_call->setMuted(!_call->muted());
	});
	_hangup->setClickedCallback([=] {
		_call->hangup();
	});
	_call->mutedValue(
	) | rpl::on_next([=](bool muted) {
		_mute->setIconOverride(
			muted ? &st::callBarUnmuteIcon : nullptr,
			muted ? &st::callBarUnmuteIcon : nullptr);
		update();
	}, lifetime());
	_call->stateValue(
	) | rpl::on_next([=](Call::State state) {
		if (state == Call::State::Established) {
			_durationTimer.callEach(1000);
		} else {
			_durationTimer.cancel();
		}
		updateDuration();
	}, lifetime());
	session->conversationsChanged(
	) | rpl::on_next([=] {
		_name->setText(session->name(_call->peerId()));
		updateControlsGeometry();
	}, lifetime());

	paintRequest(
	) | rpl::on_next([=](QRect clip) {
		QPainter(this).fillRect(
			clip,
			_call->muted() ? st::callBarBgMuted : st::callBarBg);
	}, lifetime());
	widthValue(
	) | rpl::on_next([=] {
		updateControlsGeometry();
	}, lifetime());
}

rpl::producer<> TopBar::panelRequests() const {
	return _info->clicks() | rpl::to_empty;
}

void TopBar::updateDuration() {
	const auto since = _call->establishedAt();
	if (!since || _call->state() == Call::State::Ended) {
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
