// This file is part of Shingo, a native Signal client.
#pragma once

class QBuffer;
class QMediaPlayer;
class QVideoSink;

namespace Media {

// A GIF, which Signal sends as a silent MP4, looping in the chat like
// Signal-Desktop's GIF.dom.tsx; each frame goes to `frame`.
class GifPlayer final {
public:
	GifPlayer(QByteArray data, Fn<void(QImage)> frame);
	~GifPlayer();

	void setPaused(bool paused);

private:
	// The player goes first, before what it plays from and to.
	std::unique_ptr<QBuffer> _buffer;
	std::unique_ptr<QVideoSink> _sink;
	std::unique_ptr<QMediaPlayer> _player;
	bool _paused = false;

};

} // namespace Media
