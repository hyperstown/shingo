// This file is part of Shingo, a native Signal client.
#include "media/media_gif.h"

#include <QtCore/QBuffer>
#include <QtMultimedia/QMediaPlayer>
#include <QtMultimedia/QVideoFrame>
#include <QtMultimedia/QVideoSink>

namespace Media {

GifPlayer::GifPlayer(QByteArray data, Fn<void(QImage)> frame)
: _buffer(std::make_unique<QBuffer>())
, _sink(std::make_unique<QVideoSink>())
, _player(std::make_unique<QMediaPlayer>()) {
	_buffer->setData(std::move(data));
	_buffer->open(QIODevice::ReadOnly);
	_player->setLoops(QMediaPlayer::Infinite);
	_player->setVideoSink(_sink.get());
	QObject::connect(
		_sink.get(),
		&QVideoSink::videoFrameChanged,
		[=](const QVideoFrame &video) {
			if (video.isValid()) {
				auto image = video.toImage();
				if (!image.isNull()) {
					frame(std::move(image));
				}
			}
		});
	QObject::connect(
		_player.get(),
		&QMediaPlayer::errorOccurred,
		[=](QMediaPlayer::Error error, const QString &text) {
			if (error != QMediaPlayer::NoError) {
				qWarning() << "GIF player:" << text;
			}
		});
	_player->setSourceDevice(_buffer.get());
	_player->play();
}

GifPlayer::~GifPlayer() {
	_player->stop();
}

void GifPlayer::setPaused(bool paused) {
	if (_paused == paused) {
		return;
	}
	_paused = paused;
	if (paused) {
		_player->pause();
	} else {
		_player->play();
	}
}

} // namespace Media
