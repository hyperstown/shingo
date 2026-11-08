// This file is part of Shingo, a native Signal client.
#include "media/media_probe.h"

#include "core/core_service.h"
#include "media/media_files.h"

#include <QtCore/QBuffer>
#include <QtMultimedia/QAudioBuffer>
#include <QtMultimedia/QAudioDecoder>
#include <QtMultimedia/QMediaPlayer>
#include <QtMultimedia/QVideoFrame>
#include <QtMultimedia/QVideoSink>

namespace Media {
namespace {

// Longer audio gets no waveform, like Signal-Desktop's computeWaveform.
constexpr auto kMaxWaveformDuration = crl::time(15 * 60 * 1000);

// A file that neither plays nor fails by then is given up on.
constexpr auto kTimeout = crl::time(15000);

// The first frame is kept this large at most.
constexpr auto kThumbnailMax = 1024;
constexpr auto kThumbnailQuality = 85;

// See `audioWaveform` in SignalService.proto.
constexpr auto kMaxWaveformSize = 100;
constexpr auto kHalfSize = kMaxWaveformSize / 2;

// Quieter than this, in dB, is silence on the waveform.
constexpr auto kNoiseBed = -60.;

} // namespace

// The mean square of the samples in each of up to 100 bars: when the
// bars run out, pairs of them merge and each takes twice the samples.
// Signal-Desktop's ts/util/waveformBuilder.std.ts, as the core has it
// for the voice messages we record.
class WaveformBuilder final {
public:
	void push(float64 sample) {
		auto index = _length >> _shift;
		if (index >= kMaxWaveformSize) {
			for (auto i = 0; i != kHalfSize; ++i) {
				_waveform[i] = (_waveform[i * 2] + _waveform[i * 2 + 1]) / 2.;
			}
			std::fill(
				_waveform.begin() + kHalfSize,
				_waveform.end(),
				0.);
			++_shift;
			index = kHalfSize;
		}
		_waveform[index] += sample * sample / float64(1ULL << _shift);
		++_length;
	}

	[[nodiscard]] QByteArray collect() {
		auto length = int(_length >> _shift);
		const auto last = _length % (1ULL << _shift);
		if (last != 0) {
			_waveform[length] *= float64(1ULL << _shift) / last;
			++length;
		}
		auto result = QByteArray(length, 0);
		for (auto i = 0; i != length; ++i) {
			const auto value = std::max(
				10. * std::log10(_waveform[i]) - kNoiseBed,
				0.) / -kNoiseBed;
			result[i] = char(uchar(std::clamp(
				std::round(value * 255.),
				0.,
				255.)));
		}
		return result;
	}

private:
	std::array<float64, kMaxWaveformSize> _waveform = {};
	uint64 _length = 0;
	int _shift = 0;

};

Prober::Prober(not_null<Core::Service*> service)
: _service(service)
, _timeout([=] { finish({}); }) {
}

Prober::~Prober() = default;

bool Prober::Wanted(const Data::Attachment &attachment) {
	if (attachment.state != Data::AttachmentState::Ready
		|| attachment.path.isEmpty()) {
		return false;
	} else if (attachment.kind == Data::AttachmentKind::Voice) {
		return attachment.waveform.isEmpty() || (attachment.duration <= 0.);
	} else if (attachment.kind == Data::AttachmentKind::Audio) {
		return (attachment.duration <= 0.);
	}
	return attachment.video() && attachment.thumbnail.isEmpty();
}

void Prober::request(const Data::Attachment &attachment) {
	if (!Wanted(attachment) || _requested.contains(attachment.id)) {
		return;
	}
	_requested.emplace(attachment.id);
	_queue.push_back(attachment);
	if (!_current) {
		next();
	}
}

void Prober::next() {
	if (_queue.empty()) {
		return;
	}
	_current = std::move(_queue.front());
	_queue.pop_front();
	_duration = 0;
	_timeout.callOnce(kTimeout);
	const auto path = _current->path;
	const auto video = _current->video();
	crl::async([=, weak = base::make_weak(this)] {
		auto data = ReadFile(path);
		crl::on_main(weak, [=, data = std::move(data)]() mutable {
			if (data.isEmpty()) {
				finish({});
			} else if (video) {
				probeVideo(std::move(data));
			} else {
				probeAudio(std::move(data));
			}
		});
	});
}

void Prober::probeAudio(QByteArray data) {
	_buffer = std::make_unique<QBuffer>();
	_buffer->setData(std::move(data));
	_buffer->open(QIODevice::ReadOnly);
	_waveform = std::make_unique<WaveformBuilder>();
	// In the file's own format: the decoder converting it stalls.
	_decoder = std::make_unique<QAudioDecoder>();

	// An audio file only needs its length.
	const auto lengthOnly = (_current->kind != Data::AttachmentKind::Voice);
	const auto decoder = _decoder.get();
	QObject::connect(decoder, &QAudioDecoder::durationChanged, [=](
			qint64 duration) {
		if (duration <= 0) {
			return;
		}
		_duration = duration;
		if (lengthOnly || duration > kMaxWaveformDuration) {
			finish({ .duration = duration / 1000. });
		}
	});
	// The decoder goes on once its buffer is read, which bufferReady
	// doesn't always find available yet.
	const auto decoded = std::make_shared<crl::time>(0);
	const auto drain = [=] {
		for (auto buffer = decoder->read()
			; buffer.isValid()
			; buffer = decoder->read()) {
			*decoded = (buffer.startTime() + buffer.duration()) / 1000;
			const auto format = buffer.format();
			const auto step = format.bytesPerSample();
			if (!step) {
				continue;
			}
			auto sample = buffer.constData<char>();
			for (auto i = qsizetype(), count = buffer.sampleCount()
				; i != count
				; ++i, sample += step) {
				_waveform->push(format.normalizedSampleValue(sample));
			}
		}
	};
	QObject::connect(decoder, &QAudioDecoder::bufferReady, drain);
	QObject::connect(
		decoder,
		&QAudioDecoder::bufferAvailableChanged,
		[=](bool available) {
			if (available) {
				drain();
			}
		});
	QObject::connect(decoder, &QAudioDecoder::finished, [=] {
		const auto duration = std::max(_duration, *decoded);
		finish({
			.waveform = _waveform->collect(),
			.duration = duration / 1000.,
		});
	});
	QObject::connect(
		decoder,
		qOverload<QAudioDecoder::Error>(&QAudioDecoder::error),
		[=](QAudioDecoder::Error error) {
			qWarning() << "Audio prober:" << decoder->errorString();
			finish({});
		});
	_decoder->setSourceDevice(_buffer.get());
	_decoder->start();
}

void Prober::probeVideo(QByteArray data) {
	_buffer = std::make_unique<QBuffer>();
	_buffer->setData(std::move(data));
	_buffer->open(QIODevice::ReadOnly);
	_player = std::make_unique<QMediaPlayer>();
	_sink = std::make_unique<QVideoSink>();
	_player->setVideoSink(_sink.get());

	QObject::connect(
		_player.get(),
		&QMediaPlayer::durationChanged,
		[=](qint64 duration) {
			_duration = duration;
		});
	QObject::connect(
		_sink.get(),
		&QVideoSink::videoFrameChanged,
		[=](const QVideoFrame &frame) {
			if (frame.isValid()) {
				frameReady(frame.toImage());
			}
		});
	QObject::connect(
		_player.get(),
		&QMediaPlayer::errorOccurred,
		[=](QMediaPlayer::Error error, const QString &text) {
			if (error != QMediaPlayer::NoError) {
				qWarning() << "Video prober:" << text;
				finish({});
			}
		});
	_player->setSourceDevice(_buffer.get());
	_player->play();
}

void Prober::frameReady(QImage frame) {
	if (frame.isNull() || !_current) {
		return;
	}
	const auto dimensions = frame.size();
	if (std::max(frame.width(), frame.height()) > kThumbnailMax) {
		frame = frame.scaled(
			kThumbnailMax,
			kThumbnailMax,
			Qt::KeepAspectRatio,
			Qt::SmoothTransformation);
	}
	auto jpeg = QByteArray();
	auto buffer = QBuffer(&jpeg);
	buffer.open(QIODevice::WriteOnly);
	frame.convertToFormat(QImage::Format_RGB32).save(
		&buffer,
		"JPEG",
		kThumbnailQuality);
	finish({
		.duration = _duration / 1000.,
		.thumbnail = std::move(jpeg),
		.dimensions = dimensions,
	});
}

void Prober::finish(Data::AttachmentMedia media) {
	if (!_current) {
		return;
	}
	const auto id = _current->id;
	_current = std::nullopt;
	_timeout.cancel();
	const auto found = !media.waveform.isEmpty()
		|| (media.duration > 0.)
		|| !media.thumbnail.isEmpty();
	if (found) {
		_service->setAttachmentMedia(id, media);
	}
	// They may be what called us: they go once that's done.
	const auto release = [](auto &object) {
		if (object) {
			QObject::disconnect(object.get(), nullptr, nullptr, nullptr);
			object.release()->deleteLater();
		}
	};
	if (_decoder) {
		QObject::disconnect(_decoder.get(), nullptr, nullptr, nullptr);
		_decoder->stop();
	}
	if (_player) {
		QObject::disconnect(_player.get(), nullptr, nullptr, nullptr);
		_player->stop();
	}
	release(_decoder);
	release(_player);
	release(_sink);
	release(_buffer);
	_waveform = nullptr;
	crl::on_main(this, [=] {
		next();
	});
}

std::vector<float64> WaveformBars(const QByteArray &waveform, int count) {
	auto result = std::vector<float64>(std::max(count, 0), 0.);
	if (waveform.isEmpty() || count <= 0) {
		return result;
	}
	const auto stride = waveform.size() / float64(count);
	for (auto i = 0; i != count; ++i) {
		auto sum = 0.;
		auto samples = 0;
		const auto till = std::min((i + 1) * stride, float64(waveform.size()));
		for (auto j = int(std::round(i * stride)); j < till; ++j) {
			sum += uchar(waveform[j]) / 255.;
			++samples;
		}
		// More bars than the waveform has: they share its values.
		result[i] = samples
			? (sum / samples)
			: (uchar(waveform[std::min(int(i * stride), int(waveform.size()) - 1)])
				/ 255.);
	}
	return result;
}

} // namespace Media
