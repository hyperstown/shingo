// This file is part of Shingo, a native Signal client.
#pragma once

namespace Calls {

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

	// The call's era from the call server, which names it in the history.
	[[nodiscard]] const QString &eraId() const;
	void setEraId(QString eraId);
	// We told the group we joined; leaving tells them again.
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
	rpl::lifetime _lifetime;

};

} // namespace Calls
