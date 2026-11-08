// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/weak_ptr.h"
#include "data/data_types.h"

class QAudioOutput;
class QBuffer;
class QMediaPlayer;

namespace Core {
class Service;
} // namespace Core

namespace Media {

// Voice messages and audio files, one at a time across the app, like
// Signal-Desktop's global message audio (ts/state/ducks/audioPlayer.ts).
class AudioPlayer final : public base::has_weak_ptr {
public:
	struct State {
		int64 attachmentId = 0;
		int64 messageId = 0;
		QString conversationId;
		crl::time position = 0;
		crl::time duration = 0;
		// Also while the file is read, before it really plays.
		bool playing = false;
	};

	explicit AudioPlayer(not_null<Core::Service*> service);
	~AudioPlayer();

	// Starts an attachment of `message` at `progress` of its length, or
	// from where it is if it's the one playing and no `progress` is given.
	void play(
		const Data::Message &message,
		const Data::Attachment &attachment,
		std::optional<float64> progress = std::nullopt);
	void pause();
	void resume();
	void seek(float64 progress);
	void stop();

	// Signal-Desktop's PlaybackRateButton: 1, 1.5, 2 and 0.5 in turn.
	void nextRate();
	[[nodiscard]] float64 rate() const;

	[[nodiscard]] const State &state() const;
	// With each change of what plays and as it plays.
	[[nodiscard]] rpl::producer<> updates() const;
	// What played to its end, for the chat to play the next.
	[[nodiscard]] rpl::producer<State> finished() const;

private:
	void start(QByteArray data);
	void createPlayer();
	void clear();

	const not_null<Core::Service*> _service;
	// The player goes first, before what it plays from and to.
	std::unique_ptr<QBuffer> _buffer;
	std::unique_ptr<QAudioOutput> _output;
	std::unique_ptr<QMediaPlayer> _player;
	State _state;
	float64 _rate = 1.;
	// Where to start once the file is read and its length known.
	float64 _startProgress = 0.;
	// Tells files read for something no longer wanted.
	int _generation = 0;
	rpl::event_stream<> _updates;
	rpl::event_stream<State> _finished;

};

} // namespace Media
