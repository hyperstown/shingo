// This file is part of Shingo, a native Signal client.
//
// Group calls, mirroring Signal-Desktop's CallingClass
// (calling.preload.ts): joining and ringing a group's call, peeking at it
// and its history.
#include "calls/calls_instance.h"

#include "base/call_delayed.h"
#include "calls/calls_devices.h"
#include "calls/calls_group_call.h"
#include "calls/calls_group_panel.h"
#include "calls/calls_media.h"
#include "core/core_service.h"
#include "core/settings.h"
#include "data/data_session.h"

#include <QtCore/QCborArray>
#include <QtCore/QCborMap>
#include <QtCore/QCborValue>
#include <QtCore/QUuid>

namespace Calls {
namespace {

// How long the window shows that the call is over before closing.
constexpr auto kGroupEndedShowDuration = crl::time(1500);

// Signal rings a group's members when starting its call only while the
// group is smaller than this (isConversationTooBigToRing.dom.ts).
constexpr auto kMaxRingSize = 16;

// An audio level above this, of 32767, counts as speaking.
constexpr auto kSpeakingLevel = 4915;

// The video we ask for of each participant.
constexpr auto kTileVideoWidth = 640;
constexpr auto kTileVideoHeight = 480;

// A call link's call goes by "link:" and its room id in hex.
[[nodiscard]] QByteArray GroupIdOf(const QString &conversationId) {
	return conversationId.startsWith(u"link:"_q)
		? QByteArray::fromHex(conversationId.mid(5).toLatin1())
		: QByteArray::fromBase64(conversationId.mid(6).toLatin1());
}

[[nodiscard]] QString ConversationIdOf(const QByteArray &groupId) {
	return u"group:"_q + QString::fromLatin1(groupId.toBase64());
}

} // namespace

GroupCall *Instance::currentGroup() const {
	return _currentGroup.current();
}

rpl::producer<GroupCall*> Instance::currentGroupValue() const {
	return _currentGroup.value();
}

int Instance::peekCount(const QString &conversationId) const {
	const auto i = _peeks.find(conversationId);
	return (i != end(_peeks)) ? i->second.count : 0;
}

rpl::producer<QString> Instance::peekUpdates() const {
	return _peekUpdates.events();
}

void Instance::peek(const QString &conversationId) {
	if (_fakeGroup) {
		_peeks[conversationId] = { .count = 3 };
		_peekUpdates.fire_copy(conversationId);
		return;
	} else if (!_calls || _fakePeer) {
		return;
	}
	auto &request = _authRequests[conversationId];
	if (request.peek) {
		return;
	}
	request.peek = true;
	_session->service()->requestGroupCallAuth(conversationId, true);
}

void Instance::startGroupCall(const QString &conversationId, bool video) {
	if (_call) {
		showPanel();
		return;
	} else if (_groupCall) {
		if (_groupCall->conversationId() == conversationId) {
			if (_groupCall->state() == GroupCall::State::Ringing) {
				acceptGroupRing();
			}
			_groupPanel->showAndActivate();
		}
		return;
	}
	const auto conversation = _session->conversation(conversationId);
	if (!conversation || !conversation->group || conversation->left) {
		return;
	}
	createGroupCall(conversationId, video);
	// Like Signal-Desktop's lobby: starting a call rings a small group,
	// joining one that goes on doesn't.
	_groupCall->shouldRing = !peekCount(conversationId)
		&& (conversation->members < kMaxRingSize);
	if (_fakeGroup) {
		fakeGroupJoin();
	} else {
		connectGroupCall();
	}
	_groupPanel->showAndActivate();
}

void Instance::fakeGroupJoin() {
	const auto call = _groupCall.get();
	call->setState(GroupCall::State::Joined);
	auto participants = std::vector<GroupCall::Participant>();
	auto demuxId = uint32(16);
	for (const auto &conversation : _session->conversations()) {
		if (conversation.group
			|| _session->isSelf(conversation.id)
			|| participants.size() == 3) {
			continue;
		}
		participants.push_back({
			.demuxId = demuxId,
			.id = conversation.id,
			.audioMuted = (participants.size() == 1),
			.addedTime = demuxId,
		});
		demuxId += 16;
	}
	call->setParticipants(std::move(participants));
	call->setSpeaking({ 16 });
}

void Instance::fakeGroupRing(const QString &conversationId) {
	if (_call || _groupCall) {
		return;
	}
	const auto ringer = ranges::find_if(
		_session->conversations(),
		[&](const Data::Conversation &conversation) {
			return !conversation.group && !_session->isSelf(conversation.id);
		});
	if (ringer == end(_session->conversations())) {
		return;
	}
	createGroupCall(conversationId, false);
	_groupCall->setRinging(ringer->id, 1);
	play(u"ringtone_minimal"_q, true);
	_groupPanel->showAndActivate();
}

void Instance::createGroupCall(
		const QString &conversationId,
		bool video,
		std::optional<Data::CallLink> link) {
	_groupCall = std::make_unique<GroupCall>(conversationId, GroupCall::Actions{
		.join = [=] { acceptGroupRing(); },
		.leave = [=] { leaveGroupCall(); },
		.setMuted = [=](bool muted) {
			if (const auto clientId = _groupCall->clientId()) {
				send(QCborMap{
					{ u"type"_q, u"set_group_audio_muted"_q },
					{ u"client_id"_q, clientId },
					{ u"muted"_q, muted },
				});
			}
		},
		.setCamera = [=](bool enabled) {
			_media->setCamera(enabled);
			if (const auto clientId = _groupCall->clientId()) {
				send(QCborMap{
					{ u"type"_q, u"set_group_video_muted"_q },
					{ u"client_id"_q, clientId },
					{ u"muted"_q, !enabled },
				});
			}
		},
		.setScreen = [=](bool enabled) {
			_media->setScreen(enabled);
			if (const auto clientId = _groupCall->clientId()) {
				send(QCborMap{
					{ u"type"_q, u"set_group_screen_share"_q },
					{ u"client_id"_q, clientId },
					{ u"enabled"_q, enabled },
				});
				send(QCborMap{
					{ u"type"_q, u"set_group_video_muted"_q },
					{ u"client_id"_q, clientId },
					{ u"muted"_q, !enabled && !_groupCall->camera() },
				});
			}
		},
		.approve = [=](QString aci, bool approved) {
			if (const auto clientId = _groupCall->clientId()) {
				send(QCborMap{
					{ u"type"_q, approved
						? u"approve_user"_q
						: u"deny_user"_q },
					{ u"client_id"_q, clientId },
					{ u"user_id"_q, QUuid(aci).toRfc4122() },
				});
			}
		},
	});
	_media = std::make_unique<Media>(_calls);
	const auto raw = _groupCall.get();
	if (link) {
		raw->setCallLink(std::move(*link));
	}
	if (video) {
		raw->setCamera(true);
	}
	_media->screenStopped(
	) | rpl::on_next([=] {
		raw->setScreen(false);
	}, raw->lifetime());
	raw->participantsChanges(
	) | rpl::on_next([=] {
		updateGroupVideo();
	}, raw->lifetime());
	_devices->apply();
	_groupPanel = std::make_unique<GroupPanel>(
		_session,
		raw,
		_media.get(),
		_devices.get());
	_currentGroup = raw;
}

void Instance::connectGroupCall() {
	_groupCall->setState(GroupCall::State::Connecting);
	send(QCborMap{
		{ u"type"_q, u"create_group_call"_q },
		{ u"group_id"_q, GroupIdOf(_groupCall->conversationId()) },
		{ u"sfu_url"_q, CallServerUrl() },
	});
}

bool Instance::handleGroupEvent(const QString &type, const QCborMap &event) {
	const auto clientId = uint32(event[u"client_id"_q].toInteger());
	const auto ours = _groupCall
		&& _groupCall->clientId()
		&& (_groupCall->clientId() == clientId);
	if (type == u"send_call_message"_q
		|| type == u"send_call_message_to_group"_q
		|| type == u"send_call_message_to_adhoc_group"_q) {
		_session->service()->sendCallOpaque(event);
	} else if (type == u"group_call_created"_q) {
		const auto groupId = event[u"group_id"_q].toByteArray();
		if (!_groupCall
			|| _groupCall->clientId()
			|| GroupIdOf(_groupCall->conversationId()) != groupId) {
			send(QCborMap{
				{ u"type"_q, u"delete_group_call"_q },
				{ u"client_id"_q, clientId },
			});
			return true;
		}
		// Mirrors Signal-Desktop's joinGroupCall.
		_groupCall->setClientId(clientId);
		send(QCborMap{ { u"type"_q, u"connect"_q }, { u"client_id"_q, clientId } });
		send(QCborMap{
			{ u"type"_q, u"set_group_audio_muted"_q },
			{ u"client_id"_q, clientId },
			{ u"muted"_q, _groupCall->muted() },
		});
		send(QCborMap{
			{ u"type"_q, u"set_group_video_muted"_q },
			{ u"client_id"_q, clientId },
			{ u"muted"_q, !_groupCall->camera() },
		});
		if (_groupCall->shouldRing) {
			send(QCborMap{
				{ u"type"_q, u"group_ring"_q },
				{ u"client_id"_q, clientId },
				{ u"recipient"_q, QCborValue(QCborValue::Null) },
			});
		}
		send(QCborMap{ { u"type"_q, u"join"_q }, { u"client_id"_q, clientId } });
	} else if (type == u"request_membership_proof"_q) {
		if (ours) {
			const auto &id = _groupCall->conversationId();
			_authRequests[id].proof = true;
			_session->service()->requestGroupCallAuth(id, true);
		}
	} else if (type == u"request_group_members"_q) {
		if (ours) {
			const auto &id = _groupCall->conversationId();
			_authRequests[id].members = true;
			_session->service()->requestGroupCallAuth(id, false);
		}
	} else if (type == u"group_connection_state"_q) {
		if (!ours) {
			return true;
		}
		using State = GroupCall::State;
		const auto state = event[u"state"_q].toString();
		qInfo() << "Calls: group call connection" << state;
		if (state == u"reconnecting"_q) {
			_groupCall->setState(State::Reconnecting);
		} else if (state == u"connected"_q && _groupCall->joinedAt()) {
			_groupCall->setState(State::Joined);
		}
	} else if (type == u"group_join_state"_q) {
		if (!ours) {
			return true;
		}
		const auto state = event[u"state"_q].toString();
		qInfo() << "Calls: group call join" << state;
		if (state == u"joining"_q) {
			_groupCall->setState(GroupCall::State::Joining);
		} else if (state == u"pending"_q) {
			_groupCall->setState(GroupCall::State::Pending);
		} else if (state == u"joined"_q) {
			_groupCall->setOurDemuxId(
				uint32(event[u"demux_id"_q].toInteger()));
			_groupCall->setState(GroupCall::State::Joined);
			groupJoined();
		}
	} else if (type == u"group_remote_devices"_q) {
		if (!ours) {
			return true;
		}
		auto participants = std::vector<GroupCall::Participant>();
		for (const auto &value : event[u"devices"_q].toArray()) {
			const auto device = value.toMap();
			const auto flag = [&](const QString &key, bool fallback) {
				const auto value = device[key];
				return value.isBool() ? value.toBool() : fallback;
			};
			participants.push_back({
				.demuxId = uint32(device[u"demux_id"_q].toInteger()),
				.id = AciOf(device[u"user_id"_q].toByteArray()),
				.audioMuted = flag(u"audio_muted"_q, false),
				.videoMuted = flag(u"video_muted"_q, true),
				.sharingScreen = flag(u"sharing_screen"_q, false),
				.addedTime = uint64(device[u"added_time"_q].toInteger()),
				.speakerTime = uint64(device[u"speaker_time"_q].toInteger()),
			});
		}
		_groupCall->setParticipants(std::move(participants));
	} else if (type == u"group_peek"_q) {
		if (ours) {
			applyPeek(_groupCall->conversationId(), event[u"info"_q].toMap());
			groupJoined();
		}
	} else if (type == u"peek_result"_q) {
		const auto requestId = uint32(event[u"request_id"_q].toInteger());
		const auto i = _peekRequests.find(requestId);
		if (i != end(_peekRequests)) {
			const auto conversationId = i->second;
			_peekRequests.erase(i);
			applyPeek(conversationId, event[u"info"_q].toMap());
		}
	} else if (type == u"group_call_ended"_q) {
		if (ours) {
			using Reason = GroupCall::EndReason;
			const auto reason = event[u"reason"_q].toString();
			qInfo() << "Calls: group call ended:" << reason;
			if (reason == u"DeniedRequestToJoinCall"_q) {
				_groupCall->endReason = Reason::Denied;
			} else if (reason == u"RemovedFromCall"_q) {
				_groupCall->endReason = Reason::Removed;
			}
			groupCallEnded();
		}
	} else if (type == u"group_ring"_q) {
		groupRingUpdate(event);
	} else if (type == u"group_audio_levels"_q) {
		if (!ours) {
			return true;
		}
		auto speaking = base::flat_set<uint32>();
		if (event[u"captured"_q].toInteger() > kSpeakingLevel) {
			speaking.emplace(0);
		}
		for (const auto &value : event[u"received"_q].toArray()) {
			const auto level = value.toMap();
			if (level[u"level"_q].toInteger() > kSpeakingLevel) {
				speaking.emplace(uint32(level[u"demux_id"_q].toInteger()));
			}
		}
		_groupCall->setSpeaking(std::move(speaking));
	} else {
		return type.startsWith(u"group_"_q);
	}
	return true;
}

bool Instance::handleGroupCoreEvent(
		const QString &type,
		const QCborMap &event) {
	if (type == u"call_opaque"_q) {
		send(QCborMap{
			{ u"type"_q, u"received_call_message"_q },
			{ u"sender"_q, event[u"sender"_q] },
			{ u"sender_device"_q, event[u"sender_device"_q] },
			{ u"local_device"_q, event[u"receiver_device"_q] },
			{ u"data"_q, event[u"data"_q] },
			{ u"age_secs"_q, event[u"age_secs"_q] },
		});
	} else if (type == u"group_call_auth"_q) {
		const auto conversationId = event[u"conversation_id"_q].toString();
		const auto i = _authRequests.find(conversationId);
		if (i == end(_authRequests)) {
			return true;
		}
		// The members come back sooner than the token, so an answer
		// settles only what it was asked for.
		auto &request = i->second;
		const auto withProof = event[u"with_proof"_q].toBool();
		const auto proof = event[u"proof"_q];
		const auto members = event[u"members"_q];
		const auto clientId = (_groupCall
			&& _groupCall->conversationId() == conversationId)
			? _groupCall->clientId()
			: 0;
		if (clientId && (request.proof || request.members)) {
			send(QCborMap{
				{ u"type"_q, u"set_group_members"_q },
				{ u"client_id"_q, clientId },
				{ u"members"_q, members },
			});
		}
		request.members = false;
		if (withProof) {
			if (!proof.isByteArray()) {
				qWarning() << "Calls: no group call token from the core";
			} else if (clientId && request.proof) {
				send(QCborMap{
					{ u"type"_q, u"set_membership_proof"_q },
					{ u"client_id"_q, clientId },
					{ u"proof"_q, proof },
				});
			}
			if (request.peek && proof.isByteArray()) {
				const auto requestId = ++_peekRequestId;
				_peekRequests.emplace(requestId, conversationId);
				send(QCborMap{
					{ u"type"_q, u"peek_group_call"_q },
					{ u"request_id"_q, requestId },
					{ u"sfu_url"_q, CallServerUrl() },
					{ u"proof"_q, proof },
					{ u"members"_q, members },
				});
			}
			request.proof = request.peek = false;
		}
		if (!request.proof && !request.members && !request.peek) {
			_authRequests.erase(i);
		}
	} else if (type == u"group_call_update"_q) {
		peek(event[u"conversation_id"_q].toString());
	} else {
		return false;
	}
	return true;
}

void Instance::applyPeek(const QString &conversationId, const QCborMap &info) {
	if (conversationId.startsWith(u"link:"_q)) {
		applyLinkPeek(info);
		return;
	}
	auto peek = Peek{
		.count = int(info[u"devices"_q].toArray().size()),
		.eraId = info[u"era_id"_q].toString(),
		.callId = info[u"call_id"_q].toInteger(),
	};
	const auto creator = info[u"creator"_q];
	if (creator.isByteArray()) {
		peek.creatorId = AciOf(creator.toByteArray());
	}
	if (_groupCall
		&& _groupCall->conversationId() == conversationId
		&& !peek.eraId.isEmpty()) {
		_groupCall->setEraId(peek.eraId);
	}
	// Like Signal-Desktop's updateCallHistoryForGroupCallOnPeek: a call
	// goes to the history the first time we see it.
	if (!peek.eraId.isEmpty() && !peek.creatorId.isEmpty()) {
		recordGroupCall(
			conversationId,
			peek.callId,
			peek.creatorId,
			u"started"_q);
	}
	_peeks[conversationId] = peek;
	_peekUpdates.fire_copy(conversationId);
}

void Instance::recordGroupCall(
		const QString &conversationId,
		int64 callId,
		const QString &ringerId,
		const QString &event) {
	if (!callId
		|| (event == u"started"_q
			&& !_recordedGroupCalls.emplace(conversationId, callId).second)) {
		return;
	}
	_recordedGroupCalls.emplace(conversationId, callId);
	_session->service()->recordGroupCall(
		conversationId,
		callId,
		ringerId,
		event);
}

void Instance::groupJoined() {
	const auto call = _groupCall.get();
	if (!call
		|| call->state() != GroupCall::State::Joined
		|| call->eraId().isEmpty()
		|| call->updateSent) {
		return;
	} else if (call->callLink()) {
		callLinkJoined();
		return;
	}
	// Once per call, when both our join and its era are known.
	call->updateSent = true;
	_session->service()->sendGroupCallUpdate(
		call->conversationId(),
		call->eraId());
	const auto i = _peeks.find(call->conversationId());
	const auto creator = (i != end(_peeks)) ? i->second.creatorId : QString();
	recordGroupCall(
		call->conversationId(),
		(i != end(_peeks)) ? i->second.callId : 0,
		creator.isEmpty() ? _session->service()->account().aci : creator,
		u"accepted"_q);
}

void Instance::groupRingUpdate(const QCborMap &event) {
	const auto conversationId = ConversationIdOf(
		event[u"group_id"_q].toByteArray());
	const auto ringerId = AciOf(event[u"sender"_q].toByteArray());
	const auto ringId = event[u"ring_id"_q].toInteger();
	const auto update = event[u"update"_q].toString();
	const auto conversation = _session->conversation(conversationId);
	if (!conversation || conversation->blocked || conversation->left) {
		return;
	}
	const auto ringing = _groupCall
		&& _groupCall->state() == GroupCall::State::Ringing
		&& _groupCall->ringId() == ringId;
	// Mirrors Signal-Desktop's handleGroupCallRingUpdate.
	if (update == u"Requested"_q) {
		peek(conversationId);
		if (_call || _groupCall) {
			send(QCborMap{
				{ u"type"_q, u"cancel_group_ring"_q },
				{ u"group_id"_q, event[u"group_id"_q] },
				{ u"ring_id"_q, ringId },
				{ u"busy"_q, true },
			});
			recordGroupCall(conversationId, ringId, ringerId, u"started"_q);
			return;
		} else if (!conversation->callsRing()
			|| !Core::IncomingCallsSetting()) {
			recordGroupCall(conversationId, ringId, ringerId, u"started"_q);
			return;
		}
		createGroupCall(conversationId, false);
		_groupCall->setRinging(ringerId, ringId);
		recordGroupCall(conversationId, ringId, ringerId, u"ringing"_q);
		play(u"ringtone_minimal"_q, true);
		_groupPanel->showAndActivate();
		return;
	}
	if (ringing) {
		stopSound();
		destroyGroupCall(0);
	}
	recordGroupCall(
		conversationId,
		ringId,
		ringerId,
		(update == u"AcceptedOnAnotherDevice"_q)
			? u"accepted"_q
			: (update == u"DeclinedOnAnotherDevice"_q)
			? u"declined"_q
			: u"missed"_q);
}

void Instance::acceptGroupRing() {
	if (!_groupCall || _groupCall->state() != GroupCall::State::Ringing) {
		return;
	}
	stopSound();
	_groupCall->shouldRing = false;
	if (_fakeGroup) {
		fakeGroupJoin();
	} else {
		connectGroupCall();
	}
}

void Instance::leaveGroupCall() {
	const auto call = _groupCall.get();
	if (!call || call->state() == GroupCall::State::Ended) {
		return;
	}
	if (call->state() == GroupCall::State::Ringing) {
		stopSound();
		send(QCborMap{
			{ u"type"_q, u"cancel_group_ring"_q },
			{ u"group_id"_q, GroupIdOf(call->conversationId()) },
			{ u"ring_id"_q, call->ringId() },
			{ u"declined"_q, true },
		});
		recordGroupCall(
			call->conversationId(),
			call->ringId(),
			call->ringerId(),
			u"declined"_q);
		destroyGroupCall(0);
		return;
	}
	if (const auto clientId = call->clientId()) {
		send(QCborMap{ { u"type"_q, u"leave"_q }, { u"client_id"_q, clientId } });
		send(QCborMap{
			{ u"type"_q, u"disconnect"_q },
			{ u"client_id"_q, clientId },
		});
	}
	groupCallEnded();
}

void Instance::groupCallEnded() {
	const auto call = _groupCall.get();
	if (!call || call->state() == GroupCall::State::Ended) {
		return;
	}
	if (call->updateSent && !call->callLink()) {
		// Signal-Desktop tells the group again on leaving.
		_session->service()->sendGroupCallUpdate(
			call->conversationId(),
			call->eraId());
	}
	call->setState(GroupCall::State::Ended);
	_media->setCamera(false);
	_media->setScreen(false);
	_media->setReceivingDemuxIds({});
	play(u"navigation-cancel"_q, false);
	const auto clientId = call->clientId();
	base::call_delayed(kGroupEndedShowDuration, this, [=] {
		if (_groupCall.get() == call) {
			destroyGroupCall(clientId);
		}
	});
}

void Instance::destroyGroupCall(uint32 clientId) {
	if (clientId) {
		send(QCborMap{
			{ u"type"_q, u"delete_group_call"_q },
			{ u"client_id"_q, clientId },
		});
	}
	_currentGroup = nullptr;
	_groupPanel = nullptr;
	_media = nullptr;
	_groupCall = nullptr;
}

void Instance::updateGroupVideo() {
	const auto call = _groupCall.get();
	if (!call || !call->clientId()) {
		return;
	}
	auto resolutions = QCborArray();
	auto demuxIds = std::vector<uint32>();
	for (const auto &participant : call->participants()) {
		if (participant.videoMuted) {
			continue;
		}
		demuxIds.push_back(participant.demuxId);
		resolutions.push_back(QCborMap{
			{ u"demux_id"_q, participant.demuxId },
			{ u"width"_q, kTileVideoWidth },
			{ u"height"_q, kTileVideoHeight },
		});
	}
	send(QCborMap{
		{ u"type"_q, u"request_video"_q },
		{ u"client_id"_q, call->clientId() },
		{ u"resolutions"_q, resolutions },
		{ u"active_speaker_height"_q, kTileVideoHeight },
	});
	_media->setReceivingDemuxIds(std::move(demuxIds));
}

} // namespace Calls
