// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/timer.h"
#include "calls/calls_call.h"
#include "ui/effects/animations.h"
#include "ui/widgets/rp_window.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class FlatLabel;
} // namespace Ui

namespace Calls {

class Button;
class Media;

// The window of a 1:1 call, like Telegram's: the other side's photo or
// video, our camera in a corner and the controls at the bottom. Closing
// it while the call goes on only hides it.
class Panel final : public Ui::RpWindow {
public:
	Panel(
		not_null<Data::Session*> session,
		not_null<Call*> call,
		not_null<Media*> media);
	~Panel();

	void showAndActivate();

protected:
	void closeEvent(QCloseEvent *e) override;

private:
	void initControls();
	void stateChanged(Call::State state);
	void updateStatus();
	void updateControlsGeometry();
	void paint(QPainter &p, QRect clip);
	void paintRemoteVideo(QPainter &p);
	void paintOutgoingVideo(QPainter &p);
	[[nodiscard]] bool showRemoteVideo() const;
	[[nodiscard]] QRect outgoingRect() const;
	[[nodiscard]] QString statusText() const;

	const not_null<Data::Session*> _session;
	const not_null<Call*> _call;
	const not_null<Media*> _media;
	const not_null<Ui::FlatLabel*> _name;
	const not_null<Ui::FlatLabel*> _status;
	const not_null<Ui::FlatLabel*> _remoteMuted;
	const not_null<Button*> _screen;
	const not_null<Button*> _camera;
	const not_null<Button*> _decline;
	const not_null<Button*> _answerHangup;
	const not_null<Button*> _mute;
	Ui::Animations::Simple _hangupShown;
	base::Timer _durationTimer;
	QImage _remoteFrame;
	QImage _outgoingFrame;
	int _bodyTop = 0;
	int _buttonsTop = 0;

};

} // namespace Calls
