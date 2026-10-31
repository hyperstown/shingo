// This file is part of Shingo, a native Signal client.
#include "calls/calls_panel.h"

#include "calls/calls_button.h"
#include "calls/calls_device_menu.h"
#include "calls/calls_media.h"
#include "data/data_session.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/toast/toast.h"
#include "ui/widgets/popup_menu.h"
#include "ui/userpic.h"
#include "ui/widgets/labels.h"
#include "styles/palette.h"
#include "styles/style_calls.h"

#include <QtGui/QCloseEvent>
#include <QtGui/QPainterPath>

namespace Calls {
namespace {

constexpr auto kHangupDuration = crl::time(150);
// Long enough to read why the video stayed off.
constexpr auto kCameraFailureDuration = crl::time(5000);

[[nodiscard]] QString DurationText(crl::time duration) {
	const auto seconds = int(duration / 1000);
	const auto hours = seconds / 3600;
	const auto minutes = (seconds % 3600) / 60;
	const auto rest = seconds % 60;
	const auto two = [](int value) {
		return QString::number(value).rightJustified(2, QChar('0'));
	};
	return hours
		? u"%1:%2:%3"_q.arg(hours).arg(two(minutes), two(rest))
		: u"%1:%2"_q.arg(minutes).arg(two(rest));
}

[[nodiscard]] QString EndText(Call::EndReason reason) {
	using Reason = Call::EndReason;
	switch (reason) {
	case Reason::Busy: return u"Line busy"_q;
	case Reason::NoAnswer: return u"No answer"_q;
	case Reason::Failed: return u"Call failed"_q;
	case Reason::NeedPermission:
		return u"They have to accept your message request first"_q;
	case Reason::AcceptedElsewhere: return u"Answered on another device"_q;
	case Reason::DeclinedElsewhere: return u"Declined on another device"_q;
	case Reason::BusyElsewhere: return u"Busy on another device"_q;
	default: return u"Call ended"_q;
	}
}

// The frame scaled to cover `target`, or to fit into it if `fit`.
[[nodiscard]] QRect FrameRect(QSize frame, QRect target, bool fit) {
	if (frame.isEmpty()) {
		return target;
	}
	const auto scaled = frame.scaled(
		target.size(),
		fit ? Qt::KeepAspectRatio : Qt::KeepAspectRatioByExpanding);
	return QRect(
		target.x() + (target.width() - scaled.width()) / 2,
		target.y() + (target.height() - scaled.height()) / 2,
		scaled.width(),
		scaled.height());
}

} // namespace

Panel::Panel(
	not_null<Data::Session*> session,
	not_null<Call*> call,
	not_null<Media*> media,
	not_null<Devices*> devices)
: _session(session)
, _call(call)
, _media(media)
, _devices(devices)
, _name(Ui::CreateChild<Ui::FlatLabel>(
	body().get(),
	_session->name(call->peerId()),
	st::callName))
, _status(Ui::CreateChild<Ui::FlatLabel>(body().get(), st::callStatus))
, _remoteMuted(Ui::CreateChild<Ui::FlatLabel>(
	body().get(),
	u"Their microphone is off"_q,
	st::callStatus))
, _screen(Ui::CreateChild<Button>(
	body().get(),
	st::callScreencastOn,
	&st::callScreencastOff))
, _camera(Ui::CreateChild<Button>(
	body().get(),
	st::callCameraMute,
	&st::callCameraUnmute))
, _decline(Ui::CreateChild<Button>(body().get(), st::callHangup))
, _answerHangup(Ui::CreateChild<Button>(
	body().get(),
	st::callAnswer,
	&st::callHangup))
, _mute(Ui::CreateChild<Button>(
	body().get(),
	st::callMicrophoneMute,
	&st::callMicrophoneUnmute))
, _durationTimer([=] { updateStatus(); }) {
	setTitle(_session->name(call->peerId()));
	setTitleStyle(st::callTitle);
	setMinimumSize(QSize(st::callWidthMin, st::callHeightMin));
	resize(st::callWidth, st::callHeight);

	body()->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = QPainter(body());
		paint(p, clip);
	}, lifetime());
	body()->sizeValue(
	) | rpl::on_next([=] {
		updateControlsGeometry();
	}, lifetime());
	_session->conversationsChanged(
	) | rpl::on_next([=] {
		_name->setText(_session->name(_call->peerId()));
		body()->update();
	}, lifetime());

	initControls();
	initDeviceToggles();
}

Panel::~Panel() = default;

void Panel::initDeviceToggles() {
	const auto audio = _mute->addCornerButton(
		st::callCornerButton,
		&st::callCornerButtonInactive);
	const auto camera = _camera->addCornerButton(
		st::callCornerButton,
		&st::callCornerButtonInactive);
	audio->setClickedCallback([=] {
		_devicesMenu = ShowDevicesMenu(audio, _devices, false);
	});
	camera->setClickedCallback([=] {
		_devicesMenu = ShowDevicesMenu(camera, _devices, true);
	});
}

void Panel::initControls() {
	_decline->setText(rpl::single(u"Decline"_q));
	_decline->setClickedCallback([=] {
		_call->hangup();
	});
	_answerHangup->setClickedCallback([=] {
		const auto ringing = _call->incoming()
			&& _call->state() == Call::State::Ringing;
		if (ringing) {
			_call->answer(_call->camera());
		} else {
			_call->hangup();
		}
	});
	_mute->setClickedCallback([=] {
		_call->setMuted(!_call->muted());
	});
	_camera->setClickedCallback([=] {
		_call->setCamera(!_call->camera());
	});
	_screen->setText(rpl::single(u"Screen"_q));
	_screen->setClickedCallback([=] {
		_call->setScreen(!_call->screen());
	});

	_call->mutedValue(
	) | rpl::on_next([=](bool muted) {
		_mute->setProgress(muted ? 1. : 0.);
		_mute->setText(rpl::single(muted ? u"Unmute"_q : u"Mute"_q));
	}, lifetime());
	rpl::combine(
		_call->cameraValue(),
		_call->screenValue()
	) | rpl::on_next([=](bool camera, bool screen) {
		_camera->setProgress(camera ? 0. : 1.);
		_camera->setText(rpl::single(camera
			? u"Stop Video"_q
			: u"Start Video"_q));
		_screen->setProgress(screen ? 0. : 1.);
		if (!camera && !screen) {
			_outgoingFrame = QImage();
		}
		body()->update();
	}, lifetime());
	rpl::combine(
		_call->remoteAudioValue(),
		_call->stateValue()
	) | rpl::on_next([=](bool audio, Call::State state) {
		_remoteMuted->setVisible(!audio && state == Call::State::Established);
	}, lifetime());
	rpl::merge(
		_call->remoteVideoValue() | rpl::to_empty,
		_call->remoteScreenValue() | rpl::to_empty
	) | rpl::on_next([=] {
		if (!_call->remoteVideo()) {
			_remoteFrame = QImage();
		}
		updateControlsGeometry();
		body()->update();
	}, lifetime());

	_media->remoteFrames(
	) | rpl::on_next([=](QImage frame) {
		const auto first = _remoteFrame.isNull();
		_remoteFrame = std::move(frame);
		if (first) {
			updateControlsGeometry();
		}
		body()->update();
	}, lifetime());
	_media->localFrames(
	) | rpl::on_next([=](QImage frame) {
		_outgoingFrame = std::move(frame);
		body()->update(outgoingRect());
	}, lifetime());
	_media->cameraFailures(
	) | rpl::on_next([=](const QString &text) {
		_call->setCamera(false);
		Ui::Toast::Show(body(), Ui::Toast::Config{
			.text = { text },
			.duration = kCameraFailureDuration,
		});
	}, lifetime());

	_call->stateValue(
	) | rpl::on_next([=](Call::State state) {
		stateChanged(state);
	}, lifetime());
}

void Panel::stateChanged(Call::State state) {
	using State = Call::State;
	const auto ended = (state == State::Ended);
	const auto waiting = _call->incoming()
		&& (state == State::Starting || state == State::Ringing);
	const auto hangup = !waiting;
	if (hangup && !_hangupShown.animating() && _answerHangup->isVisible()) {
		_hangupShown.start([=](float64 value) {
			_answerHangup->setProgress(value);
		}, 0., 1., kHangupDuration);
	} else if (hangup) {
		_answerHangup->setProgress(1.);
	}
	_answerHangup->setText(rpl::single(waiting
		? u"Accept"_q
		: u"End Call"_q));
	_decline->setVisible(waiting);
	_screen->setVisible(!waiting && !ended);
	if (ended) {
		_remoteFrame = QImage();
		_outgoingFrame = QImage();
	}
	for (const auto button : { _answerHangup, _mute, _camera }) {
		button->setVisible(!ended);
	}
	if (state == State::Established) {
		_durationTimer.callEach(1000);
	} else {
		_durationTimer.cancel();
	}
	updateStatus();
	updateControlsGeometry();
}

QString Panel::statusText() const {
	using State = Call::State;
	switch (_call->state()) {
	case State::Starting:
		return _call->incoming() ? u"Connecting…"_q : u"Calling…"_q;
	case State::Ringing:
		return _call->incoming()
			? (_call->video()
				? u"Signal video call"_q
				: u"Signal voice call"_q)
			: u"Ringing…"_q;
	case State::Connecting: return u"Connecting…"_q;
	case State::Reconnecting: return u"Reconnecting…"_q;
	case State::Established:
		return DurationText(crl::now() - _call->establishedAt());
	case State::Ended: return EndText(_call->endReason());
	}
	Unexpected("State in Panel::statusText.");
}

void Panel::updateStatus() {
	_status->setText(statusText());
	updateControlsGeometry();
}

bool Panel::showRemoteVideo() const {
	return _call->remoteVideo() && !_remoteFrame.isNull();
}

void Panel::updateControlsGeometry() {
	const auto size = body()->size();
	if (size.isEmpty()) {
		return;
	}
	_buttonsTop = size.height() - st::callBottomControlsHeight;
	_bodyTop = std::max(
		(_buttonsTop - st::callBodyHeight) / 2,
		st::callInnerPadding);
	const auto video = showRemoteVideo();
	const auto labelWidth = size.width() - 2 * st::callInnerPadding;
	auto top = video ? st::callInnerPadding : (_bodyTop + st::callNameTop);
	for (const auto label : { _name, _status, _remoteMuted }) {
		label->resizeToWidth(std::min(labelWidth, label->textMaxWidth()));
	}
	_name->moveToLeft((size.width() - _name->width()) / 2, top);
	top = video
		? (top + _name->height())
		: (_bodyTop + st::callStatusTop);
	_status->moveToLeft((size.width() - _status->width()) / 2, top);
	_remoteMuted->moveToLeft(
		(size.width() - _remoteMuted->width()) / 2,
		video
			? (_buttonsTop - _remoteMuted->height())
			: (_bodyTop + st::callRemoteMutedTop));

	auto buttons = std::vector<not_null<Button*>>();
	for (const auto button : {
			_screen,
			_camera,
			_decline,
			_answerHangup,
			_mute }) {
		if (!button->isHidden()) {
			buttons.push_back(button);
		}
	}
	const auto buttonWidth = st::callAnswer.button.width;
	auto left = (size.width() - int(buttons.size()) * buttonWidth) / 2;
	for (const auto button : buttons) {
		button->moveToLeft(left, _buttonsTop);
		left += buttonWidth;
	}
	body()->update();
}

QRect Panel::outgoingRect() const {
	const auto size = st::callOutgoingSize;
	return QRect(
		QPoint(
			body()->width() - st::callInnerPadding - size.width(),
			st::callInnerPadding),
		size);
}

void Panel::paint(QPainter &p, QRect clip) {
	p.fillRect(clip, st::callBgOpaque);
	if (showRemoteVideo()) {
		paintRemoteVideo(p);
	} else {
		const auto size = st::callPhotoSize;
		const auto rect = QRect(
			(body()->width() - size) / 2,
			_bodyTop + st::callPhotoTop,
			size,
			size);
		if (rect.intersects(clip)) {
			const auto &peerId = _call->peerId();
			Ui::PaintUserpic(
				p,
				rect,
				_session->userpic(peerId, size),
				peerId,
				_session->name(peerId));
		}
	}
	if (!_outgoingFrame.isNull()) {
		paintOutgoingVideo(p);
	}
}

void Panel::paintRemoteVideo(QPainter &p) {
	auto hq = PainterHighQualityEnabler(p);
	// Screens are shown whole; a camera fills the window unless it's
	// turned the other way.
	const auto fit = _call->remoteScreen()
		|| ((_remoteFrame.width() > _remoteFrame.height())
			!= (body()->width() > body()->height()));
	p.drawImage(
		FrameRect(_remoteFrame.size(), body()->rect(), fit),
		_remoteFrame);
	// Darker at the top, so the name reads over light video.
	auto shadow = st::callBgButton->c;
	auto gradient = QLinearGradient(0, 0, 0, st::callTopShadowHeight);
	gradient.setColorAt(0., shadow);
	shadow.setAlpha(0);
	gradient.setColorAt(1., shadow);
	p.fillRect(
		0,
		0,
		body()->width(),
		st::callTopShadowHeight,
		gradient);
}

void Panel::paintOutgoingVideo(QPainter &p) {
	auto hq = PainterHighQualityEnabler(p);
	const auto rect = outgoingRect();
	auto path = QPainterPath();
	path.addRoundedRect(rect, st::callOutgoingRadius, st::callOutgoingRadius);
	p.save();
	p.setClipPath(path);
	p.drawImage(
		FrameRect(_outgoingFrame.size(), rect, false),
		_outgoingFrame);
	p.restore();
}

void Panel::showAndActivate() {
	if (isHidden()) {
		show();
	}
	raise();
	activateWindow();
}

void Panel::closeEvent(QCloseEvent *e) {
	if (_call->state() != Call::State::Ended) {
		e->ignore();
		hide();
		return;
	}
	RpWindow::closeEvent(e);
}

} // namespace Calls
