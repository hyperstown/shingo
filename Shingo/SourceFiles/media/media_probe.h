// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/timer.h"
#include "base/weak_ptr.h"
#include "data/data_types.h"

#include <deque>

class QAudioDecoder;
class QBuffer;
class QMediaPlayer;
class QVideoSink;

namespace Core {
class Service;
} // namespace Core

namespace Media {

class WaveformBuilder;

// Measures what Signal's apps don't always send: an audio file's
// loudness and length, a video's length, size and first frame. One file
// at a time; the core keeps what it finds, so each is measured once.
class Prober final : public base::has_weak_ptr {
public:
	explicit Prober(not_null<Core::Service*> service);
	~Prober();

	// Whether the attachment lacks what the prober finds.
	[[nodiscard]] static bool Wanted(const Data::Attachment &attachment);
	void request(const Data::Attachment &attachment);

private:
	void next();
	void probeAudio(QByteArray data);
	void probeVideo(QByteArray data);
	void frameReady(QImage frame);
	void finish(Data::AttachmentMedia media);

	const not_null<Core::Service*> _service;
	std::deque<Data::Attachment> _queue;
	base::flat_set<int64> _requested;
	std::optional<Data::Attachment> _current;
	// The decoder and player go first, before what they read and fill.
	std::unique_ptr<QBuffer> _buffer;
	std::unique_ptr<QVideoSink> _sink;
	std::unique_ptr<WaveformBuilder> _waveform;
	std::unique_ptr<QAudioDecoder> _decoder;
	std::unique_ptr<QMediaPlayer> _player;
	crl::time _duration = 0;
	base::Timer _timeout;

};

// `count` bars from 0 to 1 out of a waveform of any length, like
// Signal-Desktop's waveformToPeaks (ts/hooks/useComputePeaks.dom.ts).
[[nodiscard]] std::vector<float64> WaveformBars(
	const QByteArray &waveform,
	int count);

} // namespace Media
