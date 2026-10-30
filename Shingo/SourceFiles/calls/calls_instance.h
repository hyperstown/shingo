// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/weak_ptr.h"

class QCborMap;
class QMediaPlayer;
class QAudioOutput;
struct ShingoCalls;

namespace Data {
class Session;
} // namespace Data

namespace Calls {

class Call;
class FakePeer;
class Media;
class Panel;

// Owns libshingocalls and the call there is. Signaling goes between it and
// the core through here, like Signal-Desktop's CallingClass
// (calling.preload.ts) passes it between RingRTC and libsignal.
class Instance final : public base::has_weak_ptr {
public:
	explicit Instance(not_null<Data::Session*> session);
	~Instance();

	// False when WebRTC couldn't start.
	[[nodiscard]] bool available() const;
	// Calls someone, or shows the call there already is.
	void startCall(const QString &peerId, bool video);
	[[nodiscard]] Call *current() const;
	[[nodiscard]] rpl::producer<Call*> currentValue() const;
	void showPanel();

private:
	static void Wake(void *context);

	void processEvents();
	void handleEvent(const QCborMap &event);
	void handleCoreEvent(const QCborMap &event);
	void send(const QCborMap &command);
	void createCall(const QString &peerId, bool incoming, bool video);
	void requestIceServers(int64 callId);
	void proceed(int64 callId, const QCborValue &servers);
	void sendSignal(const QCborMap &signal);
	void startFakePeer(const QString &mode);
	void answer(bool video);
	void setMuted(bool muted);
	void setCamera(bool enabled);
	void setScreen(bool enabled);
	void updateVideo();
	void callEnded(const QString &reason);
	void record(const QString &event, crl::time duration = 0);
	void destroyCall(int64 callId);
	void play(const QString &sound, bool loop);
	void stopSound();

	const not_null<Data::Session*> _session;
	ShingoCalls *_calls = nullptr;
	std::unique_ptr<Call> _call;
	rpl::variable<Call*> _current = nullptr;
	std::unique_ptr<Media> _media;
	std::unique_ptr<Panel> _panel;
	std::unique_ptr<QMediaPlayer> _player;
	std::unique_ptr<QAudioOutput> _audioOutput;
	// The other side when trying calls without a phone, and who it is.
	std::unique_ptr<FakePeer> _fakePeer;
	QString _fakePeerId;
	// Whether the offers we passed on were for video, for the history of
	// calls that never rang.
	base::flat_map<int64, bool> _offeredVideo;
	rpl::lifetime _lifetime;

};

} // namespace Calls
