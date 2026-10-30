// This file is part of Shingo, a native Signal client.
#include "calls/calls_call.h"

namespace Calls {

Call::Call(QString peerId, bool incoming, bool video, Actions actions)
: _peerId(std::move(peerId))
, _incoming(incoming)
, _video(video)
, _actions(std::move(actions))
, _camera(video) {
}

const QString &Call::peerId() const {
	return _peerId;
}

bool Call::incoming() const {
	return _incoming;
}

bool Call::video() const {
	return _video;
}

int64 Call::id() const {
	return _id;
}

void Call::setId(int64 id) {
	_id = id;
}

Call::State Call::state() const {
	return _state.current();
}

rpl::producer<Call::State> Call::stateValue() const {
	return _state.value();
}

Call::EndReason Call::endReason() const {
	return _endReason;
}

crl::time Call::establishedAt() const {
	return _establishedAt;
}

void Call::setState(State state) {
	if (_state.current() == State::Ended) {
		return;
	} else if (state == State::Established && !_establishedAt) {
		_establishedAt = crl::now();
	}
	_state = state;
}

void Call::end(EndReason reason) {
	if (_state.current() == State::Ended) {
		return;
	}
	_endReason = reason;
	_state = State::Ended;
}

void Call::answer(bool video) {
	_actions.answer(video);
}

void Call::hangup() {
	_actions.hangup();
}

bool Call::muted() const {
	return _muted.current();
}

rpl::producer<bool> Call::mutedValue() const {
	return _muted.value();
}

void Call::setMuted(bool muted) {
	_muted = muted;
	_actions.setMuted(muted);
}

bool Call::camera() const {
	return _camera.current();
}

rpl::producer<bool> Call::cameraValue() const {
	return _camera.value();
}

void Call::setCamera(bool enabled) {
	_camera = enabled;
	if (enabled) {
		_screen = false;
	}
	_actions.setCamera(enabled);
}

bool Call::screen() const {
	return _screen.current();
}

rpl::producer<bool> Call::screenValue() const {
	return _screen.value();
}

void Call::setScreen(bool enabled) {
	_screen = enabled;
	if (enabled) {
		_camera = false;
	}
	_actions.setScreen(enabled);
}

rpl::producer<bool> Call::remoteAudioValue() const {
	return _remoteAudio.value();
}

rpl::producer<bool> Call::remoteVideoValue() const {
	return _remoteVideo.value();
}

bool Call::remoteVideo() const {
	return _remoteVideo.current();
}

rpl::producer<bool> Call::remoteScreenValue() const {
	return _remoteScreen.value();
}

bool Call::remoteScreen() const {
	return _remoteScreen.current();
}

void Call::setRemoteAudio(bool enabled) {
	_remoteAudio = enabled;
}

void Call::setRemoteVideo(bool enabled) {
	_remoteVideo = enabled;
}

void Call::setRemoteScreen(bool enabled) {
	_remoteScreen = enabled;
}

rpl::producer<bool> Call::relayedValue() const {
	return _relayed.value();
}

void Call::setRelayed(bool relayed) {
	_relayed = relayed;
}

rpl::lifetime &Call::lifetime() {
	return _lifetime;
}

} // namespace Calls
