// This file is part of Shingo, a native Signal client.
#include "calls/calls_group_panel.h"

#include "calls/calls_button.h"
#include "calls/calls_device_menu.h"
#include "calls/calls_media.h"
#include "core/core_service.h"
#include "data/data_session.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/toast/toast.h"
#include "ui/widgets/popup_menu.h"
#include "ui/userpic.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"
#include "styles/palette.h"
#include "styles/style_calls.h"

#include <QtGui/QCloseEvent>
#include <QtGui/QPainterPath>

namespace Calls {
namespace {

// Long enough to read why the video stayed off.
constexpr auto kCameraFailureDuration = crl::time(5000);

[[nodiscard]] QString DurationText(crl::time duration) {
	const auto seconds = int(duration / 1000);
	const auto two = [](int value) {
		return QString::number(value).rightJustified(2, QChar('0'));
	};
	return (seconds >= 3600)
		? u"%1:%2:%3"_q.arg(seconds / 3600).arg(
			two((seconds % 3600) / 60),
			two(seconds % 60))
		: u"%1:%2"_q.arg(seconds / 60).arg(two(seconds % 60));
}

// The frame scaled to cover `target`.
[[nodiscard]] QRect CoverRect(QSize frame, QRect target) {
	if (frame.isEmpty()) {
		return target;
	}
	const auto scaled = frame.scaled(
		target.size(),
		Qt::KeepAspectRatioByExpanding);
	return QRect(
		target.x() + (target.width() - scaled.width()) / 2,
		target.y() + (target.height() - scaled.height()) / 2,
		scaled.width(),
		scaled.height());
}

} // namespace

GroupPanel::GroupPanel(
	not_null<Data::Session*> session,
	not_null<GroupCall*> call,
	not_null<Media*> media,
	not_null<Devices*> devices)
: _session(session)
, _call(call)
, _media(media)
, _devices(devices)
, _title(Ui::CreateChild<Ui::FlatLabel>(
	body().get(),
	title(),
	st::groupCallTitleLabel))
, _status(Ui::CreateChild<Ui::FlatLabel>(
	body().get(),
	st::groupCallSubtitleLabel))
, _screen(Ui::CreateChild<Button>(
	body().get(),
	st::callScreencastOn,
	&st::callScreencastOff))
, _camera(Ui::CreateChild<Button>(
	body().get(),
	st::callCameraMute,
	&st::callCameraUnmute))
, _decline(Ui::CreateChild<Button>(body().get(), st::callHangup))
, _answerLeave(Ui::CreateChild<Button>(
	body().get(),
	st::callAnswer,
	&st::callHangup))
, _mute(Ui::CreateChild<Button>(
	body().get(),
	st::callMicrophoneMute,
	&st::callMicrophoneUnmute))
, _pendingName(Ui::CreateChild<Ui::FlatLabel>(
	body().get(),
	st::groupCallPendingLabel))
, _approve(Ui::CreateChild<Ui::RoundButton>(
	body().get(),
	rpl::single(u"Let in"_q),
	st::groupCallPendingApprove))
, _deny(Ui::CreateChild<Ui::RoundButton>(
	body().get(),
	rpl::single(u"Deny"_q),
	st::groupCallPendingDeny))
, _durationTimer([=] { updateStatus(); }) {
	setTitle(title());
	setTitleStyle(st::callTitle);
	setMinimumSize(QSize(st::callWidthMin, st::callHeightMin));
	resize(st::callWidth, st::callHeight);

	body()->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = Painter(body());
		paint(p, clip);
	}, lifetime());
	body()->sizeValue(
	) | rpl::on_next([=] {
		updateControlsGeometry();
	}, lifetime());
	rpl::merge(
		_session->conversationsChanged(),
		_call->callLinkChanges(),
		_call->pendingChanges()
	) | rpl::on_next([=] {
		_title->setText(title());
		setTitle(title());
		updateStatus();
		body()->update();
	}, lifetime());

	initControls();
	initDeviceToggles();
}

GroupPanel::~GroupPanel() = default;

void GroupPanel::initDeviceToggles() {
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

QString GroupPanel::title() const {
	const auto link = _call->callLink();
	return link
		? CallLinkTitle(*link)
		: _session->name(_call->conversationId());
}

QString GroupPanel::pendingId() const {
	const auto &pending = _call->pending();
	return (pending.empty()
		|| _call->state() == GroupCall::State::Ringing
		|| _call->state() == GroupCall::State::Ended)
		? QString()
		: pending.front();
}

QRect GroupPanel::pendingRect() const {
	const auto skip = st::groupCallTileSkip;
	return QRect(
		skip,
		st::groupCallHeaderHeight,
		body()->width() - 2 * skip,
		st::groupCallPendingHeight);
}

void GroupPanel::initControls() {
	_decline->setText(rpl::single(u"Decline"_q));
	_decline->setClickedCallback([=] {
		_call->leave();
	});
	_answerLeave->setClickedCallback([=] {
		if (_call->state() == GroupCall::State::Ringing) {
			_call->join();
		} else {
			_call->leave();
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
	_approve->setClickedCallback([=] {
		if (const auto id = pendingId(); !id.isEmpty()) {
			_call->approve(id, true);
		}
	});
	_deny->setClickedCallback([=] {
		if (const auto id = pendingId(); !id.isEmpty()) {
			_call->approve(id, false);
		}
	});

	_call->mutedValue(
	) | rpl::on_next([=](bool muted) {
		_mute->setProgress(muted ? 1. : 0.);
		_mute->setText(rpl::single(muted ? u"Unmute"_q : u"Mute"_q));
		refreshTiles();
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
			_ownFrame = QImage();
		}
		refreshTiles();
	}, lifetime());
	rpl::merge(
		_call->participantsChanges(),
		_call->speakingChanges()
	) | rpl::on_next([=] {
		refreshTiles();
		updateStatus();
	}, lifetime());

	_media->groupFrames(
	) | rpl::on_next([=](const std::pair<uint32, QImage> &frame) {
		_frames[frame.first] = frame.second;
		const auto i = ranges::find(_tiles, frame.first, &Tile::demuxId);
		if (i != end(_tiles)) {
			body()->update(i->rect);
		}
	}, lifetime());
	_media->cameraFailures(
	) | rpl::on_next([=](const QString &text) {
		_call->setCamera(false);
		Ui::Toast::Show(body(), Ui::Toast::Config{
			.text = { text },
			.duration = kCameraFailureDuration,
		});
	}, lifetime());
	_media->localFrames(
	) | rpl::on_next([=](QImage frame) {
		_ownFrame = std::move(frame);
		const auto i = ranges::find(_tiles, 0u, &Tile::demuxId);
		if (i != end(_tiles)) {
			body()->update(i->rect);
		}
	}, lifetime());

	_call->stateValue(
	) | rpl::on_next([=](GroupCall::State state) {
		stateChanged(state);
	}, lifetime());
}

void GroupPanel::stateChanged(GroupCall::State state) {
	using State = GroupCall::State;
	const auto ringing = (state == State::Ringing);
	const auto ended = (state == State::Ended);
	_answerLeave->setProgress(ringing ? 0. : 1.);
	_answerLeave->setText(rpl::single(ringing
		? u"Accept"_q
		: u"Leave"_q));
	_decline->setVisible(ringing);
	_screen->setVisible(!ringing && !ended);
	_camera->setVisible(!ringing && !ended);
	_mute->setVisible(!ringing && !ended);
	_answerLeave->setVisible(!ended);
	if (state == State::Joined) {
		_durationTimer.callEach(1000);
	} else {
		_durationTimer.cancel();
	}
	if (ended) {
		_frames.clear();
		_ownFrame = QImage();
	}
	refreshTiles();
	updateStatus();
	updateControlsGeometry();
}

QString GroupPanel::statusText() const {
	using State = GroupCall::State;
	switch (_call->state()) {
	case State::Ringing:
		return u"%1 is calling the group"_q.arg(
			_session->name(_call->ringerId()));
	case State::Connecting: return u"Connecting…"_q;
	case State::Joining: return u"Joining…"_q;
	case State::Pending: return u"Waiting to be let in…"_q;
	case State::Reconnecting: return u"Reconnecting…"_q;
	case State::Ended: switch (_call->endReason) {
		case GroupCall::EndReason::Denied:
			return u"You weren't let into the call"_q;
		case GroupCall::EndReason::Removed:
			return u"You were removed from the call"_q;
		case GroupCall::EndReason::Left:
			return u"You left the call"_q;
		}
		break;
	case State::Joined: {
		const auto count = int(_call->participants().size()) + 1;
		return u"%1 · %2"_q.arg(
			(count == 1)
				? u"1 participant"_q
				: u"%1 participants"_q.arg(count),
			DurationText(crl::now() - _call->joinedAt()));
	}
	}
	Unexpected("State in GroupPanel::statusText.");
}

void GroupPanel::updateStatus() {
	_status->setText(statusText());
	updateControlsGeometry();
}

void GroupPanel::refreshTiles() {
	_tiles.clear();
	const auto state = _call->state();
	if (state != GroupCall::State::Ringing
		&& state != GroupCall::State::Ended) {
		_tiles.push_back({
			.demuxId = 0,
			.id = _session->service()->account().aci,
			.video = _call->camera() || _call->screen(),
			.muted = _call->muted(),
		});
		auto participants = _call->participants();
		ranges::sort(participants, ranges::less(), [](const auto &p) {
			return std::make_pair(p.addedTime, p.demuxId);
		});
		for (const auto &participant : participants) {
			_tiles.push_back({
				.demuxId = participant.demuxId,
				.id = participant.id,
				.video = !participant.videoMuted,
				.muted = participant.audioMuted,
			});
		}
	}
	updateControlsGeometry();
}

void GroupPanel::updateControlsGeometry() {
	const auto size = body()->size();
	if (size.isEmpty()) {
		return;
	}
	const auto labelWidth = size.width() - 2 * st::callInnerPadding;
	for (const auto label : { _title, _status }) {
		label->resizeToWidth(std::min(labelWidth, label->textMaxWidth()));
	}
	_title->moveToLeft(
		(size.width() - _title->width()) / 2,
		st::groupCallTitleTop);
	_status->moveToLeft(
		(size.width() - _status->width()) / 2,
		st::groupCallSubtitleTop);

	const auto pending = !pendingId().isEmpty();
	for (const auto widget : std::initializer_list<not_null<QWidget*>>{
			_pendingName,
			_approve,
			_deny }) {
		widget->setVisible(pending);
	}
	auto tilesTop = st::groupCallHeaderHeight;
	if (pending) {
		const auto rect = pendingRect();
		const auto &padding = st::groupCallPendingPadding;
		const auto skip = st::groupCallPendingSkip;
		auto right = rect.x() + rect.width() - padding.right();
		for (const auto button : { _approve, _deny }) {
			right -= button->width();
			button->moveToLeft(
				right,
				rect.y() + (rect.height() - button->height()) / 2);
			right -= skip;
		}
		const auto nameLeft = rect.x()
			+ padding.left()
			+ st::groupCallPendingPhotoSize
			+ skip;
		_pendingName->setText(u"%1 wants to join"_q.arg(
			_session->name(pendingId())));
		_pendingName->resizeToWidth(std::max(
			std::min(right - nameLeft, _pendingName->textMaxWidth()),
			1));
		_pendingName->moveToLeft(
			nameLeft,
			rect.y() + (rect.height() - _pendingName->height()) / 2);
		tilesTop += rect.height() + st::groupCallTileSkip;
	}

	_buttonsTop = size.height() - st::callBottomControlsHeight;
	auto buttons = std::vector<not_null<Button*>>();
	for (const auto button : {
			_screen,
			_camera,
			_decline,
			_answerLeave,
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

	// A grid as square as it gets, like Telegram's video tiles.
	const auto count = int(_tiles.size());
	if (count) {
		const auto skip = st::groupCallTileSkip;
		const auto area = QRect(
			skip,
			tilesTop,
			size.width() - 2 * skip,
			_buttonsTop - tilesTop - skip);
		const auto columns = int(std::ceil(std::sqrt(double(count))));
		const auto rows = (count + columns - 1) / columns;
		const auto width = (area.width() - (columns - 1) * skip) / columns;
		const auto height = (area.height() - (rows - 1) * skip) / rows;
		for (auto i = 0; i != count; ++i) {
			const auto row = i / columns;
			const auto column = i % columns;
			// The last row's tiles are centered when it isn't full.
			const auto inRow = (row == rows - 1)
				? (count - row * columns)
				: columns;
			const auto shift = (columns - inRow) * (width + skip) / 2;
			_tiles[i].rect = QRect(
				area.x() + shift + column * (width + skip),
				area.y() + row * (height + skip),
				width,
				height);
		}
	}
	body()->update();
}

void GroupPanel::paint(Painter &p, QRect clip) {
	p.fillRect(clip, st::groupCallBg);
	if (_call->state() == GroupCall::State::Ringing) {
		paintRinging(p);
		return;
	}
	for (const auto &tile : _tiles) {
		if (tile.rect.intersects(clip)) {
			paintTile(p, tile);
		}
	}
	if (!pendingId().isEmpty() && pendingRect().intersects(clip)) {
		paintPending(p);
	}
}

void GroupPanel::paintPending(Painter &p) {
	const auto rect = pendingRect();
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(Qt::NoPen);
	p.setBrush(st::groupCallMembersBg);
	const auto radius = st::groupCallPendingRadius;
	p.drawRoundedRect(rect, radius, radius);
	const auto id = pendingId();
	const auto size = st::groupCallPendingPhotoSize;
	Ui::PaintUserpic(
		p,
		QRect(
			rect.x() + st::groupCallPendingPadding.left(),
			rect.y() + (rect.height() - size) / 2,
			size,
			size),
		_session->userpic(id, size),
		id,
		_session->name(id));
}

void GroupPanel::paintRinging(Painter &p) {
	const auto size = st::callPhotoSize;
	const auto rect = QRect(
		(body()->width() - size) / 2,
		(_buttonsTop - size) / 2,
		size,
		size);
	const auto &id = _call->conversationId();
	Ui::PaintUserpic(
		p,
		rect,
		_session->userpic(id, size),
		id,
		_session->name(id));
}

void GroupPanel::paintTile(Painter &p, const Tile &tile) {
	auto hq = PainterHighQualityEnabler(p);
	const auto rect = tile.rect;
	const auto radius = st::groupCallTileRadius;
	auto path = QPainterPath();
	path.addRoundedRect(rect, radius, radius);
	p.save();
	p.setClipPath(path);
	p.fillRect(rect, st::groupCallMembersBg);
	const auto ours = (tile.demuxId == 0);
	const auto frame = ours
		? &_ownFrame
		: [&]() -> const QImage* {
			const auto i = _frames.find(tile.demuxId);
			return (i != end(_frames)) ? &i->second : nullptr;
		}();
	if (tile.video && frame && !frame->isNull()) {
		p.drawImage(CoverRect(frame->size(), rect), *frame);
	} else {
		const auto size = std::min(
			st::groupCallTilePhotoSize,
			rect.height() / 2);
		Ui::PaintUserpic(
			p,
			QRect(
				rect.x() + (rect.width() - size) / 2,
				rect.y() + (rect.height() - size) / 2,
				size,
				size),
			_session->userpic(tile.id, size),
			tile.id,
			ours ? _session->service()->selfProfile().name : _session->name(tile.id));
	}

	// The name over a shadow at the bottom, with a mark when muted.
	auto shadow = st::groupCallBg->c;
	const auto shadowTop = rect.y() + rect.height() - st::groupCallTileShadowHeight;
	auto gradient = QLinearGradient(0, shadowTop, 0, rect.y() + rect.height());
	shadow.setAlpha(0);
	gradient.setColorAt(0., shadow);
	shadow.setAlpha(192);
	gradient.setColorAt(1., shadow);
	p.fillRect(
		rect.x(),
		shadowTop,
		rect.width(),
		st::groupCallTileShadowHeight,
		gradient);
	const auto &muted = st::groupCallTileMutedIcon;
	auto left = rect.x() + st::groupCallTileNameLeft;
	const auto baseline = rect.y()
		+ rect.height()
		- st::groupCallTileNameBottom
		- st::semiboldFont->height;
	if (tile.muted) {
		const auto iconTop = baseline
			+ (st::semiboldFont->height - muted.height()) / 2;
		muted.paint(p, left, iconTop, body()->width());
		// Struck through, as Telegram's CrossLineAnimation draws it.
		auto pen = QPen(st::groupCallVideoTextFg->c);
		pen.setWidth(st::groupCallTileMutedLine);
		pen.setCapStyle(Qt::RoundCap);
		p.setPen(pen);
		p.drawLine(
			left + st::groupCallTileMutedLine,
			iconTop + st::groupCallTileMutedLine,
			left + muted.width() - st::groupCallTileMutedLine,
			iconTop + muted.height() - st::groupCallTileMutedLine);
		left += muted.width() + st::groupCallTileMutedSkip;
	}
	p.setFont(st::semiboldFont);
	p.setPen(st::groupCallVideoTextFg);
	const auto name = ours ? u"You"_q : _session->name(tile.id);
	p.drawTextLeft(
		left,
		baseline,
		body()->width(),
		st::semiboldFont->elided(
			name,
			rect.x() + rect.width() - st::groupCallTileNameLeft - left));
	p.restore();

	if (_call->speaking().contains(tile.demuxId)) {
		const auto width = st::groupCallTileSpeakingWidth;
		auto pen = QPen(st::groupCallMemberActiveIcon->c);
		pen.setWidth(width);
		p.setPen(pen);
		p.setBrush(Qt::NoBrush);
		p.drawRoundedRect(
			QRectF(rect).marginsRemoved(
				QMarginsF(width / 2., width / 2., width / 2., width / 2.)),
			radius,
			radius);
	}
}

void GroupPanel::showAndActivate() {
	if (isHidden()) {
		show();
	}
	raise();
	activateWindow();
}

void GroupPanel::closeEvent(QCloseEvent *e) {
	if (_call->state() != GroupCall::State::Ended) {
		e->ignore();
		hide();
		return;
	}
	RpWindow::closeEvent(e);
}

} // namespace Calls
