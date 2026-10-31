// This file is part of Shingo, a native Signal client.
#include "calls/calls_media.h"

#include "calls/calls_api.h"
#include "calls/calls_devices.h"
#include "core/settings.h"

#include <QtGui/QGuiApplication>
#include <QtGui/QScreen>
#include <QtMultimedia/QCamera>
#include <QtMultimedia/QCameraDevice>
#include <QtMultimedia/QMediaDevices>
#include <QtMultimedia/QScreenCapture>
#include <QtMultimedia/QVideoFrame>

namespace Calls {
namespace {

// Camera video goes out at 30 frames a second and screens at 15, like
// Signal-Desktop's capturers; RingRTC scales the camera to 960x720 itself.
constexpr auto kCameraInterval = crl::time(33);
constexpr auto kScreenInterval = crl::time(66);
constexpr auto kReceiveInterval = crl::time(16);
// Bigger screens are scaled down before sending.
constexpr auto kMaxScreenWidth = 1920;
constexpr auto kMaxScreenHeight = 1080;
// What the camera is asked for at most.
constexpr auto kMaxCameraWidth = 1280;
constexpr auto kMaxCameraHeight = 720;
// The largest remote frame we take, 4K in either orientation.
constexpr auto kMaxReceivePixels = 3840 * 2160;
constexpr auto kPreviewWidth = 480;

[[nodiscard]] QCameraFormat ChooseFormat(const QCameraDevice &device) {
	auto result = QCameraFormat();
	auto best = 0;
	for (const auto &format : device.videoFormats()) {
		const auto size = format.resolution();
		if (size.width() > kMaxCameraWidth
			|| size.height() > kMaxCameraHeight
			|| format.maxFrameRate() < 15.) {
			continue;
		}
		const auto score = size.width() * size.height();
		if (score > best) {
			best = score;
			result = format;
		}
	}
	return result;
}

} // namespace

Media::Media(not_null<ShingoCalls*> calls)
: _calls(calls)
, _receiveTimer([=] { receive(); }) {
	_cameraSession.setVideoSink(&_cameraSink);
	_screenSession.setVideoSink(&_screenSink);
	QObject::connect(
		&_cameraSink,
		&QVideoSink::videoFrameChanged,
		[=](const QVideoFrame &frame) {
			if (_camera) {
				send(frame, kCameraInterval);
			}
		});
	QObject::connect(
		&_screenSink,
		&QVideoSink::videoFrameChanged,
		[=](const QVideoFrame &frame) {
			if (_screen) {
				send(frame, kScreenInterval);
			}
		});
	// Another camera chosen while ours is on takes its place.
	Core::SettingsChanges(
	) | rpl::filter([=] {
		return _camera && (_camera->cameraDevice() != ChosenCamera());
	}) | rpl::on_next([=] {
		setCamera(false);
		setCamera(true);
	}, _lifetime);
}

Media::~Media() = default;

rpl::producer<QString> Media::cameraFailures() const {
	return _cameraFailures.events();
}

void Media::setCamera(bool enabled) {
	if (!enabled) {
		_cameraSession.setCamera(nullptr);
		_camera = nullptr;
		return;
	} else if (_camera) {
		return;
	}
	// Reported after the caller is done turning the camera on.
	const auto fail = [=](QString text) {
		crl::on_main(this, [=] {
			_cameraFailures.fire_copy(text);
		});
	};
	const auto device = ChosenCamera();
	if (device.isNull()) {
		qWarning() << "Calls: no camera";
		fail(u"No camera could be found. Please make sure that your "
			"camera is connected to the computer."_q);
		return;
	}
	setScreen(false);
	_camera = std::make_unique<QCamera>(device);
	QObject::connect(
		_camera.get(),
		&QCamera::errorOccurred,
		[=](QCamera::Error, const QString &error) {
			qWarning() << "Calls: camera failed:" << error;
			crl::on_main(this, [=] {
				if (_camera) {
					setCamera(false);
					_cameraFailures.fire(u"Couldn't enable camera. Another "
						"app may be already using the camera. Try closing "
						"other apps first."_q);
				}
			});
		});
	if (const auto format = ChooseFormat(device); !format.isNull()) {
		_camera->setCameraFormat(format);
	}
	_cameraSession.setCamera(_camera.get());
	_camera->start();
}

void Media::setScreen(bool enabled) {
	if (!enabled) {
		_screenSession.setScreenCapture(nullptr);
		_screen = nullptr;
		return;
	} else if (_screen) {
		return;
	}
	setCamera(false);
	_screen = std::make_unique<QScreenCapture>();
	_screen->setScreen(QGuiApplication::primaryScreen());
	QObject::connect(
		_screen.get(),
		&QScreenCapture::errorOccurred,
		[=](QScreenCapture::Error, const QString &error) {
			qWarning() << "Calls: screen capture failed:" << error;
			crl::on_main([=] {
				if (_screen) {
					setScreen(false);
					_screenStopped.fire({});
				}
			});
		});
	_screenSession.setScreenCapture(_screen.get());
	_screen->start();
}

rpl::producer<> Media::screenStopped() const {
	return _screenStopped.events();
}

rpl::producer<QImage> Media::localFrames() const {
	return _localFrames.events();
}

void Media::send(const QVideoFrame &frame, crl::time interval) {
	const auto now = crl::now();
	if (now - _lastSent < interval || !frame.isValid()) {
		return;
	}
	_lastSent = now;
	auto image = frame.toImage();
	if (image.isNull()) {
		return;
	}
	if (image.width() > kMaxScreenWidth || image.height() > kMaxScreenHeight) {
		image = image.scaled(
			kMaxScreenWidth,
			kMaxScreenHeight,
			Qt::KeepAspectRatio,
			Qt::SmoothTransformation);
	}
	image = std::move(image).convertToFormat(QImage::Format_RGBA8888);
	shingo_calls_send_video_frame(
		_calls,
		image.width(),
		image.height(),
		image.constBits());
	auto preview = image.scaledToWidth(
		std::min(image.width(), kPreviewWidth),
		Qt::SmoothTransformation);
	if (_camera) {
		// Like a mirror, as Telegram and Signal show the camera.
		preview = std::move(preview).flipped(Qt::Horizontal);
	}
	_localFrames.fire(std::move(preview));
}

void Media::setReceiving(bool receiving) {
	_group = false;
	setReceivingDemuxIds(receiving
		? std::vector<uint32>{ 0 }
		: std::vector<uint32>());
}

void Media::setReceivingDemuxIds(std::vector<uint32> demuxIds) {
	_demuxIds = std::move(demuxIds);
	_group = !_demuxIds.empty() && (_demuxIds != std::vector<uint32>{ 0 });
	if (_demuxIds.empty()) {
		_receiveTimer.cancel();
		_receiveBuffer = std::vector<uchar>();
		return;
	} else if (_receiveTimer.isActive()) {
		return;
	}
	_receiveBuffer.resize(kMaxReceivePixels * 4);
	_receiveTimer.callEach(kReceiveInterval);
}

rpl::producer<QImage> Media::remoteFrames() const {
	return _remoteFrames.events();
}

auto Media::groupFrames() const
-> rpl::producer<std::pair<uint32, QImage>> {
	return _groupFrames.events();
}

void Media::receive() {
	for (const auto demuxId : _demuxIds) {
		auto width = uint32_t();
		auto height = uint32_t();
		if (!shingo_calls_receive_video_frame(
				_calls,
				demuxId,
				_receiveBuffer.data(),
				_receiveBuffer.size(),
				&width,
				&height)) {
			continue;
		}
		auto frame = QImage(
			_receiveBuffer.data(),
			int(width),
			int(height),
			int(width) * 4,
			QImage::Format_RGBA8888).copy();
		if (_group) {
			_groupFrames.fire({ demuxId, std::move(frame) });
		} else {
			_remoteFrames.fire(std::move(frame));
		}
	}
}

} // namespace Calls
