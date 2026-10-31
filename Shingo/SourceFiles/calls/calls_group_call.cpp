// This file is part of Shingo, a native Signal client.
#include "calls/calls_group_call.h"

namespace Calls {

GroupCall::GroupCall(QString conversationId, Actions actions)
: _conversationId(std::move(conversationId))
, _actions(std::move(actions)) {
}

const QString &GroupCall::conversationId() const {
	return _conversationId;
}

uint32 GroupCall::clientId() const {
	return _clientId;
}

void GroupCall::setClientId(uint32 clientId) {
	_clientId = clientId;
}

const QString &GroupCall::ringerId() const {
	return _ringerId;
}

void GroupCall::setRinging(QString ringerId, int64 ringId) {
	_ringerId = std::move(ringerId);
	_ringId = ringId;
	_state = State::Ringing;
}

int64 GroupCall::ringId() const {
	return _ringId;
}

GroupCall::State GroupCall::state() const {
	return _state.current();
}

rpl::producer<GroupCall::State> GroupCall::stateValue() const {
	return _state.value();
}

void GroupCall::setState(State state) {
	if (_state.current() == State::Ended) {
		return;
	} else if (state == State::Joined && !_joinedAt) {
		_joinedAt = crl::now();
	}
	_state = state;
}

crl::time GroupCall::joinedAt() const {
	return _joinedAt;
}

uint32 GroupCall::ourDemuxId() const {
	return _ourDemuxId;
}

void GroupCall::setOurDemuxId(uint32 demuxId) {
	_ourDemuxId = demuxId;
}

void GroupCall::join() {
	_actions.join();
}

void GroupCall::leave() {
	_actions.leave();
}

bool GroupCall::muted() const {
	return _muted.current();
}

rpl::producer<bool> GroupCall::mutedValue() const {
	return _muted.value();
}

void GroupCall::setMuted(bool muted) {
	_muted = muted;
	_actions.setMuted(muted);
}

bool GroupCall::camera() const {
	return _camera.current();
}

rpl::producer<bool> GroupCall::cameraValue() const {
	return _camera.value();
}

void GroupCall::setCamera(bool enabled) {
	_camera = enabled;
	if (enabled) {
		_screen = false;
	}
	_actions.setCamera(enabled);
}

bool GroupCall::screen() const {
	return _screen.current();
}

rpl::producer<bool> GroupCall::screenValue() const {
	return _screen.value();
}

void GroupCall::setScreen(bool enabled) {
	_screen = enabled;
	if (enabled) {
		_camera = false;
	}
	_actions.setScreen(enabled);
}

const std::vector<GroupCall::Participant> &GroupCall::participants() const {
	return _participants;
}

rpl::producer<> GroupCall::participantsChanges() const {
	return _participantsChanges.events();
}

void GroupCall::setParticipants(std::vector<Participant> participants) {
	if (_participants != participants) {
		_participants = std::move(participants);
		_participantsChanges.fire({});
	}
}

const base::flat_set<uint32> &GroupCall::speaking() const {
	return _speaking;
}

rpl::producer<> GroupCall::speakingChanges() const {
	return _speakingChanges.events();
}

void GroupCall::setSpeaking(base::flat_set<uint32> speaking) {
	if (_speaking != speaking) {
		_speaking = std::move(speaking);
		_speakingChanges.fire({});
	}
}

const QString &GroupCall::eraId() const {
	return _eraId;
}

void GroupCall::setEraId(QString eraId) {
	_eraId = std::move(eraId);
}

rpl::lifetime &GroupCall::lifetime() {
	return _lifetime;
}

} // namespace Calls
