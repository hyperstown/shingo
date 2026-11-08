// This file is part of Shingo, a native Signal client.
#include "media/media_player.h"

#include "core/core_service.h"
#include "media/media_files.h"

#include <QtCore/QBuffer>
#include <QtMultimedia/QAudioOutput>
#include <QtMultimedia/QMediaPlayer>

namespace Media {
namespace {

// Signal-Desktop's PlaybackRateButton.
constexpr auto kRates = std::array{ 1., 1.5, 2., 0.5 };

} // namespace

AudioPlayer::AudioPlayer(not_null<Core::Service*> service)
: _service(service) {
}

AudioPlayer::~AudioPlayer() {
	if (_player) {
		_player->stop();
	}
}

void AudioPlayer::createPlayer() {
	if (_player) {
		return;
	}
	_player = std::make_unique<QMediaPlayer>();
	_output = std::make_unique<QAudioOutput>();
	_player->setAudioOutput(_output.get());
	if (_player->pitchCompensationAvailability()
		!= QMediaPlayer::PitchCompensationAvailability::Unavailable) {
		_player->setPitchCompensation(true);
	}
	QObject::connect(
		_player.get(),
		&QMediaPlayer::positionChanged,
		[=](qint64 position) {
			if (_state.attachmentId) {
				_state.position = position;
				_updates.fire({});
			}
		});
	QObject::connect(
		_player.get(),
		&QMediaPlayer::durationChanged,
		[=](qint64 duration) {
			if (_state.attachmentId && duration > 0) {
				_state.duration = duration;
				_updates.fire({});
			}
		});
	QObject::connect(
		_player.get(),
		&QMediaPlayer::mediaStatusChanged,
		[=](QMediaPlayer::MediaStatus status) {
			if (!_state.attachmentId) {
				return;
			} else if (status == QMediaPlayer::LoadedMedia
				&& _startProgress > 0.) {
				const auto duration = _player->duration();
				if (duration > 0) {
					_player->setPosition(qint64(duration * _startProgress));
				}
				_startProgress = 0.;
			} else if (status == QMediaPlayer::EndOfMedia) {
				auto finished = _state;
				finished.position = finished.duration;
				clear();
				_finished.fire(std::move(finished));
			} else if (status == QMediaPlayer::InvalidMedia) {
				clear();
			}
		});
	QObject::connect(
		_player.get(),
		&QMediaPlayer::errorOccurred,
		[=](QMediaPlayer::Error error, const QString &text) {
			if (error != QMediaPlayer::NoError) {
				qWarning() << "Audio player:" << text;
				clear();
			}
		});
}

void AudioPlayer::play(
		const Data::Message &message,
		const Data::Attachment &attachment,
		std::optional<float64> progress) {
	if (attachment.id == _state.attachmentId) {
		if (progress) {
			seek(*progress);
		}
		resume();
		return;
	}
	clear();
	_state = State{
		.attachmentId = attachment.id,
		.messageId = message.id,
		.conversationId = message.conversationId,
		.duration = crl::time(attachment.duration * 1000.),
		.playing = true,
	};
	_startProgress = progress.value_or(0.);
	_updates.fire({});
	if (attachment.kind == Data::AttachmentKind::Voice && !message.viewed) {
		_service->markViewed(message.id);
	}
	const auto generation = ++_generation;
	const auto path = attachment.path;
	crl::async([=, weak = base::make_weak(this)] {
		auto data = ReadFile(path);
		crl::on_main(weak, [=, data = std::move(data)]() mutable {
			if (generation == _generation) {
				start(std::move(data));
			}
		});
	});
}

void AudioPlayer::start(QByteArray data) {
	if (data.isEmpty()) {
		clear();
		return;
	}
	createPlayer();
	_buffer = std::make_unique<QBuffer>();
	_buffer->setData(std::move(data));
	_buffer->open(QIODevice::ReadOnly);
	_player->setSourceDevice(_buffer.get());
	_player->setPlaybackRate(_rate);
	if (_state.playing) {
		_player->play();
	}
}

void AudioPlayer::pause() {
	if (!_state.attachmentId || !_state.playing) {
		return;
	}
	_state.playing = false;
	if (_player && _buffer) {
		_player->pause();
	}
	_updates.fire({});
}

void AudioPlayer::resume() {
	if (!_state.attachmentId || _state.playing) {
		return;
	}
	_state.playing = true;
	if (_player && _buffer) {
		_player->play();
	}
	_updates.fire({});
}

void AudioPlayer::seek(float64 progress) {
	if (!_state.attachmentId) {
		return;
	}
	progress = std::clamp(progress, 0., 1.);
	const auto duration = (_player && _buffer) ? _player->duration() : 0;
	if (duration > 0) {
		_player->setPosition(qint64(duration * progress));
		_state.position = crl::time(duration * progress);
	} else {
		_startProgress = progress;
	}
	_updates.fire({});
}

void AudioPlayer::stop() {
	if (_state.attachmentId) {
		clear();
	}
}

void AudioPlayer::clear() {
	++_generation;
	if (_player) {
		_player->stop();
		_player->setSource(QUrl());
	}
	_buffer = nullptr;
	_startProgress = 0.;
	const auto had = (_state.attachmentId != 0);
	_state = State();
	if (had) {
		_updates.fire({});
	}
}

void AudioPlayer::nextRate() {
	const auto i = ranges::find(kRates, _rate);
	_rate = (i == end(kRates) || i + 1 == end(kRates)) ? kRates[0] : *(i + 1);
	if (_player) {
		_player->setPlaybackRate(_rate);
	}
	_updates.fire({});
}

float64 AudioPlayer::rate() const {
	return _rate;
}

auto AudioPlayer::state() const -> const State & {
	return _state;
}

rpl::producer<> AudioPlayer::updates() const {
	return _updates.events();
}

auto AudioPlayer::finished() const -> rpl::producer<State> {
	return _finished.events();
}

} // namespace Media
