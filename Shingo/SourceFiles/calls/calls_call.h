// This file is part of Shingo, a native Signal client.
#pragma once

namespace Calls {

// A 1:1 call as the panel shows it. Its state comes from the calls
// library through Instance, and what the user does goes back the same way.
class Call final {
public:
	enum class State {
		// Before it rings anywhere.
		Starting,
		// Ringing here if incoming, at the other side if outgoing.
		Ringing,
		// Answered, waiting for the media to flow.
		Connecting,
		Established,
		// The connection dropped and is being found again.
		Reconnecting,
		Ended,
	};
	enum class EndReason {
		None,
		// One side hung up, or declined.
		Hangup,
		Busy,
		NoAnswer,
		Failed,
		// The other side has to accept our message request first.
		NeedPermission,
		// We answered or declined on another device.
		AcceptedElsewhere,
		DeclinedElsewhere,
		BusyElsewhere,
	};

	struct Actions {
		Fn<void(bool video)> answer;
		Fn<void()> hangup;
		Fn<void(bool)> setMuted;
		Fn<void(bool)> setCamera;
		Fn<void(bool)> setScreen;
	};

	Call(QString peerId, bool incoming, bool video, Actions actions);

	[[nodiscard]] const QString &peerId() const;
	[[nodiscard]] bool incoming() const;
	// The caller offered a video call.
	[[nodiscard]] bool video() const;
	[[nodiscard]] int64 id() const;
	void setId(int64 id);

	[[nodiscard]] State state() const;
	[[nodiscard]] rpl::producer<State> stateValue() const;
	[[nodiscard]] EndReason endReason() const;
	// When it was first established, 0 before.
	[[nodiscard]] crl::time establishedAt() const;
	void setState(State state);
	void end(EndReason reason);

	void answer(bool video);
	void hangup();

	[[nodiscard]] bool muted() const;
	[[nodiscard]] rpl::producer<bool> mutedValue() const;
	void setMuted(bool muted);
	[[nodiscard]] bool camera() const;
	[[nodiscard]] rpl::producer<bool> cameraValue() const;
	void setCamera(bool enabled);
	[[nodiscard]] bool screen() const;
	[[nodiscard]] rpl::producer<bool> screenValue() const;
	void setScreen(bool enabled);

	[[nodiscard]] rpl::producer<bool> remoteAudioValue() const;
	[[nodiscard]] rpl::producer<bool> remoteVideoValue() const;
	[[nodiscard]] bool remoteVideo() const;
	[[nodiscard]] rpl::producer<bool> remoteScreenValue() const;
	[[nodiscard]] bool remoteScreen() const;
	void setRemoteAudio(bool enabled);
	void setRemoteVideo(bool enabled);
	void setRemoteScreen(bool enabled);
	// Through a TURN relay rather than directly.
	[[nodiscard]] rpl::producer<bool> relayedValue() const;
	void setRelayed(bool relayed);

	[[nodiscard]] rpl::lifetime &lifetime();

private:
	const QString _peerId;
	const bool _incoming = false;
	const bool _video = false;
	const Actions _actions;
	int64 _id = 0;
	rpl::variable<State> _state = State::Starting;
	EndReason _endReason = EndReason::None;
	crl::time _establishedAt = 0;
	rpl::variable<bool> _muted = false;
	rpl::variable<bool> _camera = false;
	rpl::variable<bool> _screen = false;
	rpl::variable<bool> _remoteAudio = true;
	rpl::variable<bool> _remoteVideo = false;
	rpl::variable<bool> _remoteScreen = false;
	rpl::variable<bool> _relayed = false;
	rpl::lifetime _lifetime;

};

} // namespace Calls
