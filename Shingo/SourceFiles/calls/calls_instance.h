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
class GroupCall;
class GroupPanel;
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
	// Calls someone, or joins a group's call, or shows the call there
	// already is.
	void startCall(const QString &peerId, bool video);
	[[nodiscard]] Call *current() const;
	[[nodiscard]] rpl::producer<Call*> currentValue() const;
	void showPanel();

	[[nodiscard]] GroupCall *currentGroup() const;
	[[nodiscard]] rpl::producer<GroupCall*> currentGroupValue() const;
	// Looks who is in a group's call, for the bar in its chat.
	void peek(const QString &conversationId);
	// How many are in a group's call as last peeked, 0 when none.
	[[nodiscard]] int peekCount(const QString &conversationId) const;
	// The group whose peek changed.
	[[nodiscard]] rpl::producer<QString> peekUpdates() const;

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

	// Group calls, in calls_instance_group.cpp.
	struct Peek {
		int count = 0;
		QString eraId;
		QString creatorId;
		int64 callId = 0;
	};
	// What we asked the core a group's call auth for.
	struct AuthRequest {
		bool proof = false;
		bool members = false;
		bool peek = false;
	};
	void startGroupCall(const QString &conversationId, bool video);
	void createGroupCall(const QString &conversationId, bool video);
	void connectGroupCall();
	[[nodiscard]] bool handleGroupEvent(
		const QString &type,
		const QCborMap &event);
	[[nodiscard]] bool handleGroupCoreEvent(
		const QString &type,
		const QCborMap &event);
	void groupRingUpdate(const QCborMap &event);
	void groupJoined();
	void acceptGroupRing();
	void leaveGroupCall();
	void groupCallEnded();
	void destroyGroupCall(uint32 clientId);
	void updateGroupVideo();
	void applyPeek(const QString &conversationId, const QCborMap &info);
	void recordGroupCall(
		const QString &conversationId,
		int64 callId,
		const QString &ringerId,
		const QString &event);
	// SHINGO_FAKE_CALL_PEER=group: a group's call without a call server.
	void fakeGroupJoin();
	void fakeGroupRing(const QString &conversationId);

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
	bool _fakeGroup = false;
	// Whether the offers we passed on were for video, for the history of
	// calls that never rang.
	base::flat_map<int64, bool> _offeredVideo;

	std::unique_ptr<GroupCall> _groupCall;
	rpl::variable<GroupCall*> _currentGroup = nullptr;
	std::unique_ptr<GroupPanel> _groupPanel;
	base::flat_map<QString, Peek> _peeks;
	base::flat_map<QString, AuthRequest> _authRequests;
	base::flat_map<uint32, QString> _peekRequests;
	uint32 _peekRequestId = 0;
	rpl::event_stream<QString> _peekUpdates;
	// The group calls already in the history, so peeks add them once.
	base::flat_set<std::pair<QString, int64>> _recordedGroupCalls;
	rpl::lifetime _lifetime;

};

} // namespace Calls
