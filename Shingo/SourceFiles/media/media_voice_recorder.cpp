// This file is part of Shingo, a native Signal client.
#include "media/media_voice_recorder.h"

#include <QtMultimedia/QAudioSource>
#include <QtMultimedia/QMediaDevices>

namespace Media {
namespace {

// What Signal-Desktop's recorder asks the browser for.
constexpr auto kSampleRate = 48000;
// Quieter than this, in dB, shows as silence, like Signal's waveform.
constexpr auto kNoiseBed = -60.;
// Development aid: SHINGO_FAKE_MICROPHONE records a tone that comes and
// goes instead of the microphone.
constexpr auto kFakeInterval = crl::time(50);

} // namespace

VoiceRecorder::VoiceRecorder() = default;

VoiceRecorder::~VoiceRecorder() {
	if (_source) {
		_source->stop();
	}
}

bool VoiceRecorder::start() {
	if (qEnvironmentVariableIsSet("SHINGO_FAKE_MICROPHONE")) {
		startFake();
		return true;
	}
	const auto device = QMediaDevices::defaultAudioInput();
	if (device.isNull()) {
		return false;
	}
	auto format = QAudioFormat();
	format.setSampleRate(kSampleRate);
	format.setChannelCount(1);
	format.setSampleFormat(QAudioFormat::Int16);
	if (!device.isFormatSupported(format)) {
		format = device.preferredFormat();
	}
	_format = format;
	_source = std::make_unique<QAudioSource>(device, format);
	_device = _source->start();
	if (!_device || _source->error() != QtAudio::NoError) {
		_device = nullptr;
		_source = nullptr;
		return false;
	}
	QObject::connect(_device, &QIODevice::readyRead, _device, [=] {
		read();
	});
	return true;
}

rpl::producer<float64> VoiceRecorder::levels() const {
	return _levels.events();
}

crl::time VoiceRecorder::duration() const {
	const auto rate = _format.sampleRate();
	return rate
		? (crl::time(_samples.size() / 2) * 1000 / rate)
		: crl::time(0);
}

void VoiceRecorder::startFake() {
	_format.setSampleRate(kSampleRate);
	_format.setChannelCount(1);
	_format.setSampleFormat(QAudioFormat::Int16);
	_fake = std::make_unique<base::Timer>([=] {
		const auto count = int(kSampleRate * kFakeInterval / 1000);
		auto data = QByteArray(count * 2, Qt::Uninitialized);
		auto out = reinterpret_cast<qint16*>(data.data());
		for (auto i = 0; i != count; ++i, ++_fakeFrames) {
			const auto time = _fakeFrames / double(kSampleRate);
			const auto loudness = 0.5 + 0.5 * std::sin(time * 3.);
			*out++ = qint16(std::sin(time * 440. * 2. * M_PI)
				* loudness
				* 16000.);
		}
		append(data.constData(), data.size());
	});
	_fake->callEach(kFakeInterval);
}

void VoiceRecorder::read() {
	const auto data = _device->readAll();
	append(data.constData(), data.size());
}

void VoiceRecorder::append(const char *data, qint64 size) {
	_pending.append(data, size);
	const auto frameSize = _format.bytesPerFrame();
	const auto sampleSize = _format.bytesPerSample();
	const auto channels = _format.channelCount();
	if (frameSize <= 0) {
		return;
	}
	const auto frames = int(_pending.size() / frameSize);
	if (!frames) {
		return;
	}
	auto squares = 0.;
	const auto start = _samples.size();
	_samples.resize(start + frames * 2);
	auto out = reinterpret_cast<uchar*>(_samples.data() + start);
	for (auto i = 0; i != frames; ++i) {
		const auto frame = _pending.constData() + i * frameSize;
		auto value = 0.;
		for (auto channel = 0; channel != channels; ++channel) {
			value += _format.normalizedSampleValue(
				frame + channel * sampleSize);
		}
		value /= channels;
		squares += value * value;
		const auto sample = qint16(std::clamp(
			int(std::round(value * 32767.)),
			-32768,
			32767));
		*out++ = uchar(sample & 0xFF);
		*out++ = uchar((sample >> 8) & 0xFF);
	}
	_pending.remove(0, frames * frameSize);

	const auto decibels = 10. * std::log10(std::max(squares / frames, 1e-10));
	_levels.fire(std::max(decibels - kNoiseBed, 0.) / -kNoiseBed);
}

VoiceRecording VoiceRecorder::finish() {
	if (_device) {
		read();
	}
	_fake = nullptr;
	if (_source) {
		_source->stop();
	}
	auto result = VoiceRecording{
		.samples = base::take(_samples),
		.sampleRate = _format.sampleRate(),
	};
	const auto rate = result.sampleRate;
	result.duration = rate
		? (crl::time(result.samples.size() / 2) * 1000 / rate)
		: crl::time(0);
	_device = nullptr;
	return result;
}

} // namespace Media
