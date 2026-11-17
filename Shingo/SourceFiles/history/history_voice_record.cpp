// This file is part of Shingo, a native Signal client.
#include "history/history_voice_record.h"

#include "base/event_filter.h"
#include "window/window_theme.h"
#include "ui/effects/animation_value.h"
#include "ui/effects/ripple_animation.h"
#include "ui/toast/toast.h"
#include "ui/painter.h"
#include <QtGui/QCursor>
#include <QtWidgets/QApplication>
#include "styles/palette.h"
#include "styles/style_history.h"
#include "styles/style_widgets.h"

namespace History {
namespace {

constexpr auto kSwitchDuration = crl::time(150);
constexpr auto kShowDuration = crl::time(200);
constexpr auto kOutsideDuration = crl::time(150);
// How fast the circle follows the voice, like a low-pass filter.
constexpr auto kLevelFollow = crl::time(100);
// The red dot fades out and in once in this time.
constexpr auto kDotPeriod = crl::time(1200);
// Shorter than this was a click, not a recording, as in Telegram.
constexpr auto kMinDuration = crl::time(300);

[[nodiscard]] QString FormatDuration(crl::time duration) {
	const auto centiseconds = (duration / 10) % 100;
	const auto seconds = (duration / 1000) % 60;
	const auto minutes = duration / 60000;
	return u"%1:%2,%3"_q
		.arg(minutes)
		.arg(seconds, 2, 10, QChar('0'))
		.arg(centiseconds, 2, 10, QChar('0'));
}

} // namespace

SendButton::SendButton(QWidget *parent)
: RippleButton(parent, st::historySend.ripple) {
	resize(st::historySend.width, st::historySend.height);
	setCursor(style::cur_pointer);
}

void SendButton::setType(Type type) {
	if (_type == type) {
		return;
	}
	_previous = _type;
	_type = type;
	_switch.start([=] { update(); }, 0., 1., kSwitchDuration);
}

auto SendButton::type() const -> Type {
	return _type;
}

rpl::producer<QPoint> SendButton::recordStarts() const {
	return _recordStarts.events();
}

rpl::producer<QPoint> SendButton::recordMoves() const {
	return _recordMoves.events();
}

rpl::producer<QPoint> SendButton::recordStops() const {
	return _recordStops.events();
}

void SendButton::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	const auto &position = st::historySend.rippleAreaPosition;
	paintRipple(p, position.x(), position.y());
	const auto shown = _switch.value(1.);
	if (shown < 1.) {
		paintType(p, _previous, 1. - shown);
	}
	paintType(p, _type, shown);
}

void SendButton::paintType(QPainter &p, Type type, float64 shown) {
	const auto over = isOver() || isDown();
	const auto send = (type == Type::Send);
	const auto &icon = send
		? (over ? st::historySendIconOver : st::historySendIcon)
		: (over ? st::historyRecordVoiceOver : st::historyRecordVoice);
	const auto position = send
		? st::historySendIconPosition
		: QPoint(
			(width() - icon.width()) / 2,
			(height() - icon.height()) / 2);
	const auto center = QRectF(QPointF(position), QSizeF(icon.size()))
		.center();
	const auto scale = 0.5 + 0.5 * shown;
	p.save();
	p.setOpacity(shown);
	p.translate(center);
	p.scale(scale, scale);
	p.translate(-center);
	icon.paint(p, position, width());
	p.restore();
}

void SendButton::mousePressEvent(QMouseEvent *e) {
	if (_type == Type::Record && e->button() == Qt::LeftButton) {
		_recording = true;
		_recordStarts.fire(e->globalPosition().toPoint());
		return;
	}
	RippleButton::mousePressEvent(e);
}

void SendButton::mouseMoveEvent(QMouseEvent *e) {
	if (_recording) {
		_recordMoves.fire(e->globalPosition().toPoint());
		return;
	}
	RippleButton::mouseMoveEvent(e);
}

void SendButton::mouseReleaseEvent(QMouseEvent *e) {
	if (_recording && e->button() == Qt::LeftButton) {
		_recording = false;
		_recordStops.fire(e->globalPosition().toPoint());
		return;
	}
	RippleButton::mouseReleaseEvent(e);
}

void SendButton::onStateChanged(State was, StateChangeSource source) {
	RippleButton::onStateChanged(was, source);
	update();
}

QImage SendButton::prepareRippleMask() const {
	const auto size = st::historySend.rippleAreaSize;
	return Ui::RippleAnimation::EllipseMask(QSize(size, size));
}

QPoint SendButton::prepareRippleStartPosition() const {
	return mapFromGlobal(QCursor::pos()) - st::historySend.rippleAreaPosition;
}

VoiceRecordBar::VoiceRecordBar(
	not_null<Ui::RpWidget*> parent,
	not_null<Ui::RpWidget*> composer,
	not_null<SendButton*> send)
: RpWidget(parent)
, _composer(composer)
, _send(send)
, _recorder(std::make_unique<Media::VoiceRecorder>())
, _circle(base::make_unique_q<Ui::RpWidget>(parent))
, _lock(base::make_unique_q<Ui::RpWidget>(parent))
, _lockShadow(st::historyRecordLockShadow) {
	setMouseTracking(true);
	setupCircle();
	setupLock();
	_recorder->levels(
	) | rpl::on_next([=](float64 level) {
		_level = level;
	}, lifetime());
	_animation.init([=](crl::time now) {
		frame(now);
	});
	base::install_event_filter(this, qApp, [=](not_null<QEvent*> e) {
		if (e->type() == QEvent::KeyPress
			&& static_cast<QKeyEvent*>(e.get())->key() == Qt::Key_Escape) {
			finish(false);
			return base::EventFilterResult::Cancel;
		}
		return base::EventFilterResult::Continue;
	});
	hide();
}

VoiceRecordBar::~VoiceRecordBar() = default;

void VoiceRecordBar::setupCircle() {
	const auto size = 2 * st::historyRecordMajorBlobMaxRadius;
	_circle->resize(size, size);
	_circle->setAttribute(Qt::WA_TransparentForMouseEvents);
	_circle->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(_circle.get());
		paintCircle(p);
	}, _circle->lifetime());
	_circle->events(
	) | rpl::filter([=](not_null<QEvent*> e) {
		return _locked && (e->type() == QEvent::MouseButtonRelease);
	}) | rpl::on_next([=](not_null<QEvent*> e) {
		const auto mouse = static_cast<QMouseEvent*>(e.get());
		const auto radius = st::historyRecordMainBlobMinRadius;
		const auto center = QPointF(_circle->rect().center());
		const auto delta = QPointF(mouse->pos()) - center;
		if (mouse->button() == Qt::LeftButton
			&& QPointF::dotProduct(delta, delta) <= radius * radius) {
			finish(true);
		}
	}, _circle->lifetime());
	_circle->hide();
}

void VoiceRecordBar::setupLock() {
	_lock->resize(QRect(QPoint(), st::historyRecordLockSize).marginsAdded(
		_lockShadow.extend()).size());
	_lock->setAttribute(Qt::WA_TransparentForMouseEvents);
	_lock->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(_lock.get());
		paintLock(p);
	}, _lock->lifetime());
	_lock->hide();
}

bool VoiceRecordBar::start(QPoint pressPosition) {
	if (!_recorder->start()) {
		return false;
	}
	_pressPosition = pressPosition;
	_started = _lastFrame = crl::now();
	updateGeometry();
	show();
	raise();
	_lock->show();
	_lock->raise();
	_circle->show();
	_circle->raise();
	_shown.start([=] {
		_circle->update();
		_lock->update();
	}, 0., 1., kShowDuration);
	_animation.start();
	return true;
}

void VoiceRecordBar::updateGeometry() {
	const auto composer = _composer->geometry();
	setGeometry(
		composer.x(),
		composer.y(),
		composer.width() - _send->width(),
		composer.height());
	const auto send = QRect(
		_composer->mapTo(parentWidget(), _send->pos()),
		_send->size());
	const auto center = send.center();
	_circle->move(
		center.x() - _circle->width() / 2,
		center.y() - _circle->height() / 2);
	const auto extend = _lockShadow.extend();
	const auto lockBottom = center.y()
		- st::historyRecordMajorBlobMaxRadius
		- st::historyRecordLockSkip;
	_lock->move(
		center.x() - _lock->width() / 2,
		lockBottom + extend.bottom() - _lock->height());
}

rpl::producer<Media::VoiceRecording> VoiceRecordBar::recorded() const {
	return _recorded.events();
}

rpl::producer<> VoiceRecordBar::cancelled() const {
	return _cancelled.events();
}

void VoiceRecordBar::frame(crl::time now) {
	const auto passed = std::max(now - _lastFrame, crl::time(0));
	_lastFrame = now;
	const auto follow = std::min(passed / float64(kLevelFollow), 1.);
	_shownLevel += (_level - _shownLevel) * follow;
	update();
	_circle->update();
}

void VoiceRecordBar::moveCursor(QPoint global) {
	if (_locked || _finished) {
		return;
	}
	const auto up = _pressPosition.y() - global.y();
	_lockProgress = std::clamp(
		up / float64(st::historyRecordLockDistance),
		0.,
		1.);
	_lock->update();
	if (_lockProgress >= 1.) {
		lock();
		return;
	}
	setOutside(!inField(global));
}

void VoiceRecordBar::releaseCursor(QPoint global) {
	if (_locked || _finished) {
		return;
	}
	finish(inField(global));
}

void VoiceRecordBar::setOutside(bool outside) {
	if (_outside == outside) {
		return;
	}
	_outside = outside;
	_outsideAnimation.start(
		[=] {
			update();
			_circle->update();
		},
		outside ? 0. : 1.,
		outside ? 1. : 0.,
		kOutsideDuration);
}

bool VoiceRecordBar::inField(QPoint global) const {
	const auto local = parentWidget()->mapFromGlobal(global);
	const auto field = _composer->geometry();
	// The way up to the lock is part of it.
	const auto lock = _lock->geometry();
	const auto column = QRect(
		lock.x(),
		lock.y(),
		lock.width(),
		field.y() - lock.y());
	return field.contains(local) || column.contains(local);
}

void VoiceRecordBar::lock() {
	_locked = true;
	_lockProgress = 1.;
	setOutside(false);
	_lock->hide();
	_circle->setAttribute(Qt::WA_TransparentForMouseEvents, false);
	_circle->setCursor(style::cur_pointer);
	update();
	_circle->update();
}

void VoiceRecordBar::finish(bool send) {
	if (_finished) {
		return;
	}
	_finished = true;
	_animation.stop();
	auto recording = _recorder->finish();
	if (send && recording.duration < kMinDuration) {
		Ui::Toast::Show(
			window(),
			u"Please hold the mouse button pressed "
				"to record a voice message."_q);
		send = false;
	}
	hide();
	_circle->hide();
	_lock->hide();
	if (send) {
		_recorded.fire(std::move(recording));
	} else {
		_cancelled.fire({});
	}
}

QString VoiceRecordBar::cancelText() const {
	return _locked
		? u"Cancel"_q
		: u"Release outside this field to cancel"_q;
}

QRect VoiceRecordBar::cancelRect() const {
	const auto &font = st::historyRecordFont;
	const auto row = st::historySend.height;
	const auto textWidth = font->width(cancelText());
	return QRect(
		(width() - textWidth) / 2,
		height() - row + (row - font->height) / 2,
		textWidth,
		font->height);
}

void VoiceRecordBar::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	// Over the composer on its card, round where the card is.
	Window::Theme::FillRoundedPanel(
		p,
		this,
		rect(),
		st::historyComposeDockRadius,
		st::historyComposeAreaBg);
	Window::Theme::PaintCardOutline(p, rect(), st::historyComposeDockRadius);

	const auto row = st::historySend.height;
	const auto middle = height() - row / 2.;
	const auto now = crl::now();
	const auto phase = ((now - _started) % kDotPeriod)
		/ float64(kDotPeriod);
	{
		auto hq = PainterHighQualityEnabler(p);
		const auto radius = float64(st::historyRecordDotRadius);
		p.setOpacity(0.6 + 0.4 * std::cos(phase * 2. * M_PI));
		p.setPen(Qt::NoPen);
		p.setBrush(st::historyRecordVoiceFgInactive);
		p.drawEllipse(
			QPointF(st::historyRecordDotLeft + radius, middle),
			radius,
			radius);
		p.setOpacity(1.);
	}
	const auto &font = st::historyRecordFont;
	p.setFont(font);
	p.setPen(st::historyRecordDurationFg);
	p.drawText(
		QRect(st::historyRecordDurationLeft, height() - row, width(), row),
		Qt::AlignLeft | Qt::AlignVCenter,
		FormatDuration(_recorder->duration()));

	const auto outside = _outsideAnimation.value(_outside ? 1. : 0.);
	p.setPen((_locked && _cancelOver)
		? st::historySendIconFgOver->c
		: _locked
		? st::historyRecordCancelActive->c
		: anim::color(
			st::historyRecordCancel,
			st::historyRecordCancelActive,
			outside));
	p.drawText(cancelRect(), Qt::AlignCenter, cancelText());
}

void VoiceRecordBar::mouseMoveEvent(QMouseEvent *e) {
	const auto over = _locked && cancelRect().contains(e->pos());
	if (_cancelOver != over) {
		_cancelOver = over;
		setCursor(over ? style::cur_pointer : style::cur_default);
		update();
	}
}

void VoiceRecordBar::mouseReleaseEvent(QMouseEvent *e) {
	if (_locked
		&& e->button() == Qt::LeftButton
		&& cancelRect().contains(e->pos())) {
		finish(false);
	}
}

void VoiceRecordBar::paintCircle(QPainter &p) {
	auto hq = PainterHighQualityEnabler(p);
	const auto shown = _shown.value(1.);
	const auto level = _locked ? 0. : _shownLevel;
	const auto center = QPointF(_circle->rect().center()) + QPointF(.5, .5);
	const auto color = anim::color(
		st::historyRecordVoiceFgActive,
		st::historyRecordVoiceFgInactive,
		_outsideAnimation.value(_outside ? 1. : 0.));
	const auto radius = [&](int from, int to) {
		return (from + (to - from) * level) * shown;
	};
	p.setPen(Qt::NoPen);
	p.setBrush(color);
	const auto major = radius(
		st::historyRecordMajorBlobMinRadius,
		st::historyRecordMajorBlobMaxRadius);
	p.setOpacity(st::historyRecordMajorBlobOpacity);
	p.drawEllipse(center, major, major);
	const auto minor = radius(
		st::historyRecordMinorBlobMinRadius,
		st::historyRecordMinorBlobMaxRadius);
	p.setOpacity(st::historyRecordMinorBlobOpacity);
	p.drawEllipse(center, minor, minor);
	const auto main = radius(
		st::historyRecordMainBlobMinRadius,
		st::historyRecordMainBlobMaxRadius);
	p.setOpacity(1.);
	p.drawEllipse(center, main, main);

	const auto &icon = _locked
		? st::historyRecordSendActive
		: st::historyRecordVoiceActive;
	p.setOpacity(shown);
	icon.paintInCenter(p, _circle->rect());
}

void VoiceRecordBar::paintLock(QPainter &p) {
	const auto inner = _lock->rect().marginsRemoved(_lockShadow.extend());
	const auto radius = inner.width() / 2;
	p.setOpacity(_shown.value(1.));
	_lockShadow.paint(p, inner, radius);
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(Qt::NoPen);
	p.setBrush(st::historyRecordLockBg);
	p.drawRoundedRect(inner, radius, radius);

	// A padlock whose shackle closes as the mouse goes up to it.
	const auto progress = _lockProgress;
	const auto &body = st::historyRecordLockBodySize;
	const auto line = float64(st::historyRecordLockLine);
	const auto shackleWidth = float64(st::historyRecordLockShackleWidth);
	const auto shackleHeight = float64(st::historyRecordLockShackleHeight);
	const auto centerX = inner.x() + inner.width() / 2.;
	const auto bodyTop = inner.y()
		+ st::historyRecordLockIconTop
		+ shackleHeight
		+ line;
	const auto open = (1. - progress) * shackleHeight / 2.;
	auto pen = QPen(st::historyRecordLockFg->c);
	pen.setWidthF(line);
	pen.setCapStyle(Qt::RoundCap);
	p.setPen(pen);
	p.setBrush(Qt::NoBrush);
	const auto left = centerX - shackleWidth / 2.;
	const auto right = centerX + shackleWidth / 2.;
	const auto arcTop = bodyTop - shackleHeight - open;
	auto shackle = QPainterPath();
	shackle.moveTo(left, bodyTop - open);
	shackle.lineTo(left, arcTop + shackleWidth / 2.);
	shackle.arcTo(
		QRectF(left, arcTop, shackleWidth, shackleWidth),
		180.,
		-180.);
	shackle.lineTo(right, bodyTop - (open > 0. ? open + 2. : 0.));
	p.drawPath(shackle);
	p.setPen(Qt::NoPen);
	p.setBrush(st::historyRecordLockFg);
	p.drawRoundedRect(
		QRectF(centerX - body.width() / 2., bodyTop, body.width(), body.height()),
		2.,
		2.);

	const auto &arrow = st::historyRecordLockArrow;
	p.setOpacity(_shown.value(1.) * (1. - progress));
	arrow.paint(
		p,
		inner.x() + (inner.width() - arrow.width()) / 2,
		inner.y() + st::historyRecordLockArrowTop - int(progress * 6),
		_lock->width());
}

} // namespace History
