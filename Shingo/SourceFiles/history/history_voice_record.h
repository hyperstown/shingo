// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/unique_qptr.h"
#include "media/media_voice_recorder.h"
#include "ui/effects/animations.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/shadow.h"

namespace History {

// The composer's last button, like Telegram's: it sends what was typed,
// or records a voice message while the field is empty.
class SendButton final : public Ui::RippleButton {
public:
	enum class Type {
		Send,
		Record,
	};
	explicit SendButton(QWidget *parent);

	void setType(Type type);
	[[nodiscard]] Type type() const;

	// Holding the record button records: where it was pressed, and where
	// the mouse then moves and is released, in global coordinates.
	[[nodiscard]] rpl::producer<QPoint> recordStarts() const;
	[[nodiscard]] rpl::producer<QPoint> recordMoves() const;
	[[nodiscard]] rpl::producer<QPoint> recordStops() const;

protected:
	void paintEvent(QPaintEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void onStateChanged(State was, StateChangeSource source) override;
	QImage prepareRippleMask() const override;
	QPoint prepareRippleStartPosition() const override;

private:
	void paintType(QPainter &p, Type type, float64 shown);

	Type _type = Type::Send;
	Type _previous = Type::Send;
	Ui::Animations::Simple _switch;
	bool _recording = false;
	rpl::event_stream<QPoint> _recordStarts;
	rpl::event_stream<QPoint> _recordMoves;
	rpl::event_stream<QPoint> _recordStops;

};

// Telegram's voice recording: the time and how to cancel in place of the
// field, a circle growing with the voice over the send button, and a lock
// above it to go on recording without holding the button.
class VoiceRecordBar final : public Ui::RpWidget {
public:
	VoiceRecordBar(
		not_null<Ui::RpWidget*> parent,
		not_null<Ui::RpWidget*> composer,
		not_null<SendButton*> send);
	~VoiceRecordBar();

	// False when the microphone can't be recorded.
	[[nodiscard]] bool start(QPoint pressPosition);
	// The mouse held since the press moved or was released.
	void moveCursor(QPoint global);
	void releaseCursor(QPoint global);
	void updateGeometry();

	// What was recorded, to send.
	[[nodiscard]] rpl::producer<Media::VoiceRecording> recorded() const;
	// Over without sending: cancelled or too short.
	[[nodiscard]] rpl::producer<> cancelled() const;

protected:
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;

private:
	void setupCircle();
	void setupLock();
	void frame(crl::time now);
	void finish(bool send);
	void lock();
	void setOutside(bool outside);
	[[nodiscard]] bool inField(QPoint global) const;
	[[nodiscard]] QRect cancelRect() const;
	[[nodiscard]] QString cancelText() const;
	void paintCircle(QPainter &p);
	void paintLock(QPainter &p);

	const not_null<Ui::RpWidget*> _composer;
	const not_null<SendButton*> _send;
	const std::unique_ptr<Media::VoiceRecorder> _recorder;
	const base::unique_qptr<Ui::RpWidget> _circle;
	const base::unique_qptr<Ui::RpWidget> _lock;
	const Ui::BoxShadow _lockShadow;

	Ui::Animations::Basic _animation;
	Ui::Animations::Simple _shown;
	Ui::Animations::Simple _outsideAnimation;
	crl::time _started = 0;
	crl::time _lastFrame = 0;
	float64 _level = 0.;
	float64 _shownLevel = 0.;
	float64 _lockProgress = 0.;
	QPoint _pressPosition;
	bool _outside = false;
	bool _locked = false;
	bool _cancelOver = false;
	bool _finished = false;
	rpl::event_stream<Media::VoiceRecording> _recorded;
	rpl::event_stream<> _cancelled;

};

} // namespace History
