// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"

namespace Calls {

// Signal's call server, for groups' and call links' calls.
[[nodiscard]] QString CallServerUrl();
// An ACI from the 16 bytes the calls library has it as.
[[nodiscard]] QString AciOf(const QByteArray &uuid);
// What a call link's call is called: its name, or Signal's default.
[[nodiscard]] QString CallLinkTitle(const Data::CallLink &link);

// A group's call as its window and the bar show it: ringing us, or the one
// we're in. Its state comes from the calls library through Instance.
class GroupCall final {
public:
	enum class State {
		// Someone rings the group and we haven't answered.
		Ringing,
		Connecting,
		// Waiting for the call server to let us in.
		Joining,
		// Waiting for a call link's admin to let us in.
		Pending,
		Joined,
		Reconnecting,
		Ended,
	};

	struct Participant {
		uint32 demuxId = 0;
		QString id; // Their ACI.
		bool audioMuted = false;
		bool videoMuted = true;
		bool sharingScreen = false;
		// When they came and when they last spoke most, for ordering.
		uint64 addedTime = 0;
		uint64 speakerTime = 0;

		friend inline bool operator==(
			const Participant &,
			const Participant &) = default;
	};

	struct Actions {
		Fn<void()> join;
		Fn<void()> leave;
		Fn<void(bool)> setMuted;
		Fn<void(bool)> setCamera;
		Fn<void(bool)> setScreen;
		// Lets someone waiting into a call link's call, or turns them away.
		Fn<void(QString aci, bool approved)> approve;
	};

	GroupCall(QString conversationId, Actions actions);

	[[nodiscard]] const QString &conversationId() const;
	[[nodiscard]] uint32 clientId() const;
	void setClientId(uint32 clientId);
	// Who rang, while ringing.
	[[nodiscard]] const QString &ringerId() const;
	void setRinging(QString ringerId, int64 ringId);
	[[nodiscard]] int64 ringId() const;

	[[nodiscard]] State state() const;
	[[nodiscard]] rpl::producer<State> stateValue() const;
	void setState(State state);
	// When we first joined, 0 before.
	[[nodiscard]] crl::time joinedAt() const;
	[[nodiscard]] uint32 ourDemuxId() const;
	void setOurDemuxId(uint32 demuxId);

	void join();
	void leave();

	[[nodiscard]] bool muted() const;
	[[nodiscard]] rpl::producer<bool> mutedValue() const;
	void setMuted(bool muted);
	[[nodiscard]] bool camera() const;
	[[nodiscard]] rpl::producer<bool> cameraValue() const;
	void setCamera(bool enabled);
	[[nodiscard]] bool screen() const;
	[[nodiscard]] rpl::producer<bool> screenValue() const;
	void setScreen(bool enabled);

	[[nodiscard]] const std::vector<Participant> &participants() const;
	[[nodiscard]] rpl::producer<> participantsChanges() const;
	void setParticipants(std::vector<Participant> participants);
	// Who is speaking now, by demux id; ours is 0.
	[[nodiscard]] const base::flat_set<uint32> &speaking() const;
	[[nodiscard]] rpl::producer<> speakingChanges() const;
	void setSpeaking(base::flat_set<uint32> speaking);

	// A call link's call has its link, and no group.
	[[nodiscard]] const Data::CallLink *callLink() const;
	[[nodiscard]] rpl::producer<> callLinkChanges() const;
	void setCallLink(Data::CallLink link);
	// Who waits for us, the link's admin, to let them in, by ACI.
	[[nodiscard]] const std::vector<QString> &pending() const;
	[[nodiscard]] rpl::producer<> pendingChanges() const;
	void setPending(std::vector<QString> pending);
	void approve(const QString &aci, bool approved);

	// The call's era from the call server, which names it in the history.
	[[nodiscard]] const QString &eraId() const;
	void setEraId(QString eraId);
	enum class EndReason {
		Left,
		// A call link's admin didn't let us in, or removed us.
		Denied,
		Removed,
	};
	EndReason endReason = EndReason::Left;
	// We told the group we joined, or put a call link's call in the
	// history; leaving tells the group again.
	bool updateSent = false;
	// Starting the call rings the group's members.
	bool shouldRing = false;

	[[nodiscard]] rpl::lifetime &lifetime();

private:
	const QString _conversationId;
	const Actions _actions;
	uint32 _clientId = 0;
	QString _ringerId;
	int64 _ringId = 0;
	rpl::variable<State> _state = State::Connecting;
	crl::time _joinedAt = 0;
	uint32 _ourDemuxId = 0;
	rpl::variable<bool> _muted = false;
	rpl::variable<bool> _camera = false;
	rpl::variable<bool> _screen = false;
	std::vector<Participant> _participants;
	rpl::event_stream<> _participantsChanges;
	base::flat_set<uint32> _speaking;
	rpl::event_stream<> _speakingChanges;
	QString _eraId;
	std::optional<Data::CallLink> _callLink;
	rpl::event_stream<> _callLinkChanges;
	std::vector<QString> _pending;
	rpl::event_stream<> _pendingChanges;
	rpl::lifetime _lifetime;

};

} // namespace Calls
