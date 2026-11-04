// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/weak_ptr.h"
#include "data/data_types.h"

class QCborMap;
class QMediaPlayer;
class QAudioOutput;
struct ShingoCalls;

namespace Data {
class Session;
} // namespace Data

namespace Calls {

class Call;
class Devices;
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
	// The microphone, speakers and camera calls use.
	[[nodiscard]] not_null<Devices*> devices() const;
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

	// Call links, in calls_instance_link.cpp.
	struct LinkResult {
		// The call server's answer: 200 when it worked.
		int status = 0;
		Data::CallLink link;
	};
	[[nodiscard]] static bool IsCallLinkUrl(const QString &url);
	// The link a signal.link/call URL is for, its keys without a state.
	[[nodiscard]] static std::optional<Data::CallLink> ParseCallLink(
		const QString &url);
	[[nodiscard]] static QString CallLinkUrl(const Data::CallLink &link);
	[[nodiscard]] const std::vector<Data::CallLink> &callLinks() const;
	[[nodiscard]] rpl::producer<> callLinksChanges() const;
	[[nodiscard]] const Data::CallLink *callLink(const QString &roomId) const;
	// Makes a link we're the admin of, which our other devices learn of.
	void createCallLink(Fn<void(LinkResult)> done);
	// What the call server has of a link now; kept if it's one of ours.
	void readCallLink(const Data::CallLink &link, Fn<void(LinkResult)> done);
	// A link's name for its preview, nullopt if it's gone.
	void readCallLinkName(
		const QString &url,
		Fn<void(std::optional<QString> name)> done);
	// Renames a link of ours or changes whether joining takes approval.
	void updateCallLink(
		const Data::CallLink &link,
		std::optional<QString> name,
		std::optional<bool> approval,
		Fn<void(LinkResult)> done);
	// Forgets a link and, if we're its admin, deletes it on the server.
	void deleteCallLink(const Data::CallLink &link, Fn<void(bool)> done);
	// Joins a link's call, or shows the call there already is.
	void joinCallLink(const Data::CallLink &link);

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
	void createGroupCall(
		const QString &conversationId,
		bool video,
		std::optional<Data::CallLink> link = std::nullopt);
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
	// Call links, in calls_instance_link.cpp.
	struct LinkAuth {
		QByteArray presentation;
		QByteArray publicParams;
		QByteArray endorsementKey;
	};
	void callLinkAuth(
		const Data::CallLink &link,
		bool create,
		Fn<void(LinkAuth)> done);
	void callLinkRequest(
		QCborMap command,
		Fn<void(int status, QCborMap state)> done);
	[[nodiscard]] bool handleLinkEvent(
		const QString &type,
		const QCborMap &event);
	[[nodiscard]] bool handleLinkCoreEvent(
		const QString &type,
		const QCborMap &event);
	void applyCallLinks(std::vector<Data::CallLink> links);
	// The link as the call server has it now; kept if it's ours.
	[[nodiscard]] Data::CallLink applyCallLinkState(
		Data::CallLink link,
		const QCborMap &state);
	// Saves what changed of a link in our list, keeping our admin key.
	void keepCallLink(const Data::CallLink &link);
	void applyLinkPeek(const QCborMap &info);
	void callLinkJoined();
	void recordCallLinkCall(
		const QString &roomId,
		int64 callId,
		const QString &event);

	// SHINGO_FAKE_CALL_PEER=group: a group's call without a call server.
	void fakeGroupJoin();
	void fakeGroupRing(const QString &conversationId);

	const not_null<Data::Session*> _session;
	ShingoCalls *_calls = nullptr;
	std::unique_ptr<Devices> _devices;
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

	std::vector<Data::CallLink> _callLinks;
	rpl::event_stream<> _callLinksChanges;
	// Who waits for a call link auth, by room id and whether to create.
	base::flat_map<
		std::pair<QString, bool>,
		std::vector<Fn<void(LinkAuth)>>> _linkAuthRequests;
	base::flat_map<uint32, Fn<void(int, QCborMap)>> _linkRequests;
	uint32 _linkRequestId = 0;
	// Links our other devices made, read from the call server once.
	base::flat_set<QString> _linksRead;
	// What went to the history of call links' calls: room, call, event.
	base::flat_set<std::tuple<QString, int64, QString>> _recordedLinkCalls;
	rpl::lifetime _lifetime;

};

} // namespace Calls
