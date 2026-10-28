// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/timer.h"

#include <QtMultimedia/QAudioFormat>

class QAudioSource;
class QIODevice;

namespace Media {

struct VoiceRecording {
	// 16-bit little-endian mono samples.
	QByteArray samples;
	int sampleRate = 0;
	crl::time duration = 0;
};

// Records the default microphone for a voice message.
class VoiceRecorder final {
public:
	VoiceRecorder();
	~VoiceRecorder();

	// False when there is no microphone to record.
	[[nodiscard]] bool start();
	// How loud it is as it records, from 0 to 1.
	[[nodiscard]] rpl::producer<float64> levels() const;
	[[nodiscard]] crl::time duration() const;
	[[nodiscard]] VoiceRecording finish();

private:
	void read();
	void append(const char *data, qint64 size);
	void startFake();

	std::unique_ptr<QAudioSource> _source;
	QIODevice *_device = nullptr;
	QAudioFormat _format;
	QByteArray _pending;
	QByteArray _samples;
	rpl::event_stream<float64> _levels;
	std::unique_ptr<base::Timer> _fake;
	int _fakeFrames = 0;

};

} // namespace Media
