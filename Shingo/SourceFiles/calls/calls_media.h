// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/timer.h"
#include "base/weak_ptr.h"

#include <QtMultimedia/QMediaCaptureSession>
#include <QtMultimedia/QVideoSink>

class QCamera;
class QScreenCapture;
class QVideoFrame;
struct ShingoCalls;

namespace Calls {

// The video of a call: our camera or screen going to the calls library,
// the way Signal-Desktop's GumVideoCapturer feeds RingRTC, and the other
// side's frames taken from it like its CanvasVideoRenderer does.
class Media final : public base::has_weak_ptr {
public:
	explicit Media(not_null<ShingoCalls*> calls);
	~Media();

	// Without a camera, or with one another app holds, the video stays
	// off and cameraFailures says why.
	void setCamera(bool enabled);
	[[nodiscard]] rpl::producer<QString> cameraFailures() const;
	// On Wayland the desktop portal asks which screen or window.
	void setScreen(bool enabled);
	// The screen capture stopped by itself, as when the portal was
	// cancelled.
	[[nodiscard]] rpl::producer<> screenStopped() const;

	// What we send, for the preview.
	[[nodiscard]] rpl::producer<QImage> localFrames() const;
	// Takes the other side's frames while `receiving`.
	void setReceiving(bool receiving);
	[[nodiscard]] rpl::producer<QImage> remoteFrames() const;
	// In a group call: the frames of these devices, by demux id.
	void setReceivingDemuxIds(std::vector<uint32> demuxIds);
	[[nodiscard]] auto groupFrames() const
		-> rpl::producer<std::pair<uint32, QImage>>;

private:
	void send(const QVideoFrame &frame, crl::time interval);
	void receive();

	const not_null<ShingoCalls*> _calls;
	QMediaCaptureSession _cameraSession;
	QMediaCaptureSession _screenSession;
	QVideoSink _cameraSink;
	QVideoSink _screenSink;
	std::unique_ptr<QCamera> _camera;
	std::unique_ptr<QScreenCapture> _screen;
	crl::time _lastSent = 0;
	rpl::event_stream<QImage> _localFrames;
	rpl::event_stream<> _screenStopped;
	rpl::event_stream<QString> _cameraFailures;
	rpl::lifetime _lifetime;

	base::Timer _receiveTimer;
	std::vector<uchar> _receiveBuffer;
	// Demux id 0 is the other side of a 1:1 call.
	std::vector<uint32> _demuxIds;
	bool _group = false;
	rpl::event_stream<QImage> _remoteFrames;
	rpl::event_stream<std::pair<uint32, QImage>> _groupFrames;

};

} // namespace Calls
