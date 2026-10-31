// This file is part of Shingo, a native Signal client.
#include "calls/calls_instance.h"

#include "base/call_delayed.h"
#include "calls/calls_api.h"
#include "calls/calls_call.h"
#include "calls/calls_devices.h"
#include "calls/calls_fake_peer.h"
#include "calls/calls_group_call.h"
#include "calls/calls_group_panel.h"
#include "calls/calls_media.h"
#include "calls/calls_panel.h"
#include "core/core_service.h"
#include "core/settings.h"
#include "data/data_session.h"

#include <QtCore/QCborArray>
#include <QtCore/QCborMap>
#include <QtCore/QCborValue>
#include <QtCore/QUuid>
#include <QtMultimedia/QAudioOutput>
#include <QtMultimedia/QMediaPlayer>

namespace Calls {
namespace {

// How long the window shows how a call ended before closing.
constexpr auto kEndedShowDuration = crl::time(1500);

// CallMessage.Hangup.Type.HANGUP_NEED_PERMISSION.
constexpr auto kHangupNeedPermission = 4;

// How long the fake group takes to ring us.
constexpr auto kFakeRingDelay = crl::time(2000);

[[nodiscard]] Call::EndReason ParseEndReason(const QString &reason) {
	using Reason = Call::EndReason;
	if (reason == u"LocalHangup"_q
		|| reason == u"RemoteHangup"_q
		|| reason == u"RemoteGlare"_q
		|| reason == u"RemoteReCall"_q) {
		return Reason::Hangup;
	} else if (reason == u"RemoteHangupNeedPermission"_q) {
		return Reason::NeedPermission;
	} else if (reason == u"RemoteHangupAccepted"_q) {
		return Reason::AcceptedElsewhere;
	} else if (reason == u"RemoteHangupDeclined"_q) {
		return Reason::DeclinedElsewhere;
	} else if (reason == u"RemoteHangupBusy"_q) {
		return Reason::BusyElsewhere;
	} else if (reason == u"RemoteBusy"_q) {
		return Reason::Busy;
	} else if (reason == u"Timeout"_q) {
		return Reason::NoAnswer;
	}
	return Reason::Failed;
}

} // namespace

Instance::Instance(not_null<Data::Session*> session)
: _session(session)
, _calls(shingo_calls_new(&Instance::Wake, this)) {
	_session->service()->callLinksLoaded(
	) | rpl::on_next([=](std::vector<Data::CallLink> links) {
		applyCallLinks(std::move(links));
	}, _lifetime);
	_session->service()->loadCallLinks();
	_devices = std::make_unique<Devices>(_calls
		? Fn<void(QCborMap)>([=](QCborMap command) { send(command); })
		: nullptr);
	if (!_calls) {
		return;
	}
	send(QCborMap{
		{ u"type"_q, u"set_self"_q },
		{ u"uuid"_q, QUuid(_session->service()->account().aci).toRfc4122() },
	});
	_session->service()->callEvents(
	) | rpl::on_next([=](const QCborMap &event) {
		handleCoreEvent(event);
	}, _lifetime);

	if (const auto mode = qEnvironmentVariable("SHINGO_FAKE_CALL_PEER")
		; !mode.isEmpty()) {
		startFakePeer(mode);
	}
}

void Instance::startFakePeer(const QString &mode) {
	// "group": group calls join without a call server; "group-ring:<chat
	// id>": someone rings that group.
	if (mode.startsWith(u"group"_q)) {
		_fakeGroup = true;
		if (mode.startsWith(u"group-ring:"_q)) {
			const auto id = mode.mid(11);
			base::call_delayed(kFakeRingDelay, this, [=] {
				fakeGroupRing(id);
			});
		}
		return;
	}
	_fakePeer = std::make_unique<FakePeer>(
		_session->service()->account().aci,
		[=](QCborMap command) {
			command[u"type"_q] = u"received_signal"_q;
			command[u"peer"_q] = _fakePeerId;
			send(command);
		});
	if (!_fakePeer->valid()) {
		_fakePeer = nullptr;
		return;
	}
	// "incoming:<chat id>" or "incoming-video:<chat id>": it calls us;
	// "ringing": it never answers.
	const auto colon = mode.indexOf(':');
	if (mode == u"ringing"_q) {
		_fakePeer->setAnswering(false);
	} else if (colon > 0) {
		_fakePeerId = mode.mid(colon + 1);
		_fakePeer->startCall(mode.left(colon) == u"incoming-video"_q);
	}
}

Instance::~Instance() {
	_groupPanel = nullptr;
	_groupCall = nullptr;
	_panel = nullptr;
	_media = nullptr;
	_call = nullptr;
	_fakePeer = nullptr;
	// Joins RingRTC's threads, so Wake() is never called after this.
	shingo_calls_free(base::take(_calls));
}

bool Instance::available() const {
	return _calls != nullptr;
}

not_null<Devices*> Instance::devices() const {
	return _devices.get();
}

void Instance::Wake(void *context) {
	const auto instance = static_cast<Instance*>(context);
	crl::on_main(instance, [=] {
		instance->processEvents();
	});
}

void Instance::processEvents() {
	if (!_calls) {
		return;
	}
	const auto buffer = shingo_calls_take_events(_calls);
	const auto events = QCborValue::fromCbor(QByteArray::fromRawData(
		reinterpret_cast<const char*>(buffer.data),
		qsizetype(buffer.len))).toArray();
	shingo_calls_buffer_free(buffer);
	for (const auto &event : events) {
		handleEvent(event.toMap());
	}
}

void Instance::send(const QCborMap &command) {
	const auto bytes = command.toCborValue().toCbor();
	shingo_calls_send(
		_calls,
		reinterpret_cast<const uint8_t*>(bytes.constData()),
		bytes.size());
}

Call *Instance::current() const {
	return _current.current();
}

rpl::producer<Call*> Instance::currentValue() const {
	return _current.value();
}

void Instance::showPanel() {
	if (_panel) {
		_panel->showAndActivate();
	} else if (_groupPanel) {
		_groupPanel->showAndActivate();
	}
}

void Instance::startCall(const QString &peerId, bool video) {
	if (!_calls) {
		return;
	} else if (peerId.startsWith(u"group:"_q)) {
		startGroupCall(peerId, video);
		return;
	} else if (_call) {
		showPanel();
		return;
	} else if (_groupCall) {
		return;
	}
	createCall(peerId, false, video);
	const auto service = _session->service();
	if (_fakePeer) {
		_fakePeerId = peerId;
	} else {
		service->shareProfileForCall(peerId);
	}
	send(QCborMap{
		{ u"type"_q, u"start_call"_q },
		{ u"peer"_q, peerId },
		{ u"video"_q, video },
		{ u"local_device"_q, service->account().deviceId },
	});
	if (video) {
		setCamera(true);
	}
	showPanel();
}

void Instance::createCall(
		const QString &peerId,
		bool incoming,
		bool video) {
	_call = std::make_unique<Call>(peerId, incoming, video, Call::Actions{
		.answer = [=](bool video) { answer(video); },
		.hangup = [=] { send(QCborMap{ { u"type"_q, u"hangup"_q } }); },
		.setMuted = [=](bool muted) { setMuted(muted); },
		.setCamera = [=](bool enabled) { setCamera(enabled); },
		.setScreen = [=](bool enabled) { setScreen(enabled); },
	});
	_media = std::make_unique<Media>(_calls);
	_media->screenStopped(
	) | rpl::on_next([=] {
		if (_call) {
			_call->setScreen(false);
		}
	}, _call->lifetime());
	_call->remoteVideoValue(
	) | rpl::on_next([=](bool enabled) {
		_media->setReceiving(enabled);
	}, _call->lifetime());
	_devices->apply();
	_panel = std::make_unique<Panel>(
		_session,
		_call.get(),
		_media.get(),
		_devices.get());
	_current = _call.get();
}

void Instance::handleCoreEvent(const QCborMap &event) {
	const auto type = event[u"type"_q].toString();
	if (handleGroupCoreEvent(type, event)
		|| handleLinkCoreEvent(type, event)) {
		return;
	} else if (type == u"call_signal"_q) {
		const auto signal = event[u"signal"_q].toMap();
		const auto offer = (signal[u"kind"_q].toString() == u"offer"_q);
		const auto callId = event[u"call_id"_q].toInteger();
		const auto video = signal[u"video"_q].toBool();
		if (offer) {
			_offeredVideo[callId] = video;
		}
		// Like Signal-Desktop with incoming calls turned off.
		if (offer && !Core::IncomingCallsSetting()) {
			return;
		} else if (offer && !event[u"accepted"_q].toBool()) {
			_session->service()->recordCall(
				event[u"peer"_q].toString(),
				callId,
				video,
				true,
				u"missed"_q);
			// Like Signal-Desktop, strangers learn we have to accept them
			// first rather than our phone ringing.
			const auto device = event[u"sender_device"_q];
			_session->service()->sendCallSignal(QCborMap{
				{ u"peer"_q, event[u"peer"_q] },
				{ u"call_id"_q, event[u"call_id"_q] },
				{ u"device"_q, QCborValue(QCborValue::Null) },
				{ u"signal"_q, QCborMap{
					{ u"kind"_q, u"hangup"_q },
					{ u"hangup_type"_q, kHangupNeedPermission },
					{ u"device"_q, device },
				} },
			});
			return;
		}
		auto command = event;
		command[u"type"_q] = u"received_signal"_q;
		command.remove(u"accepted"_q);
		send(command);
	} else if (type == u"call_signal_sent"_q) {
		send(QCborMap{
			{ u"type"_q, event[u"sent"_q].toBool()
				? u"message_sent"_q
				: u"message_send_failed"_q },
			{ u"call_id"_q, event[u"call_id"_q] },
		});
	} else if (type == u"ice_servers"_q) {
		const auto callId = event[u"call_id"_q].toInteger();
		if (_call
			&& _call->id() == callId
			&& _call->state() != Call::State::Ended) {
			proceed(callId, event[u"servers"_q]);
		}
	}
}

void Instance::handleEvent(const QCborMap &event) {
	const auto type = event[u"type"_q].toString();
	if (handleLinkEvent(type, event) || handleGroupEvent(type, event)) {
		return;
	} else if (type == u"audio_devices"_q) {
		_devices->applyAudioDevices(event);
		return;
	} else if (type == u"audio_devices_changed"_q) {
		_devices->refresh();
		return;
	}
	const auto callId = event[u"call_id"_q].toInteger();
	const auto ours = _call && _call->id() == callId;
	if (type == u"send_signal"_q) {
		sendSignal(event);
	} else if (type == u"outgoing_call"_q) {
		if (!_call || _call->incoming() || _call->id()) {
			send(QCborMap{
				{ u"type"_q, u"ignore"_q },
				{ u"call_id"_q, callId },
			});
			return;
		}
		_call->setId(callId);
		record(u"started"_q);
		requestIceServers(callId);
	} else if (type == u"incoming_call"_q) {
		const auto peerId = event[u"peer"_q].toString();
		const auto conversation = _session->conversation(peerId);
		// Signal-Desktop doesn't ring for blocked or muted chats either.
		if (_call
			|| _groupCall
			|| !conversation
			|| conversation->blocked
			|| conversation->muted) {
			send(QCborMap{
				{ u"type"_q, u"ignore"_q },
				{ u"call_id"_q, callId },
			});
			if (conversation && !conversation->blocked) {
				_session->service()->recordCall(
					peerId,
					callId,
					event[u"video"_q].toBool(),
					true,
					u"missed"_q);
			}
			return;
		}
		createCall(peerId, true, event[u"video"_q].toBool());
		_call->setId(callId);
		requestIceServers(callId);
	} else if (type == u"call_state"_q) {
		if (!ours) {
			return;
		}
		const auto state = event[u"state"_q].toString();
		if (state == u"ringing"_q) {
			_call->setState(Call::State::Ringing);
			if (_call->incoming()) {
				record(u"ringing"_q);
				play(u"ringtone_minimal"_q, true);
				showPanel();
			}
		} else if (state == u"connecting"_q) {
			_call->setState(_call->establishedAt()
				? Call::State::Reconnecting
				: Call::State::Connecting);
		} else if (state == u"connected"_q) {
			stopSound();
			const auto first = !_call->establishedAt();
			_call->setState(Call::State::Established);
			if (first) {
				record(u"accepted"_q);
			}
		}
	} else if (type == u"call_ended"_q) {
		if (ours) {
			callEnded(event[u"reason"_q].toString());
		}
	} else if (type == u"call_rejected"_q) {
		// Offers we didn't take, as while in another call: missed, like
		// Signal-Desktop's handleRejectedIncomingCallRequest. Crossing our
		// own call to them isn't one.
		const auto peerId = event[u"peer"_q].toString();
		if (_call && _call->peerId() == peerId) {
			return;
		}
		const auto i = _offeredVideo.find(callId);
		_session->service()->recordCall(
			peerId,
			callId,
			(i != end(_offeredVideo)) && i->second,
			true,
			u"missed"_q);
	} else if (type == u"remote_audio"_q) {
		if (_call) {
			_call->setRemoteAudio(event[u"enabled"_q].toBool());
		}
	} else if (type == u"remote_video"_q) {
		if (_call) {
			_call->setRemoteVideo(event[u"enabled"_q].toBool());
		}
	} else if (type == u"remote_sharing_screen"_q) {
		if (_call) {
			_call->setRemoteScreen(event[u"enabled"_q].toBool());
		}
	} else if (type == u"network_route"_q) {
		if (_call) {
			_call->setRelayed(event[u"relayed"_q].toBool());
		}
	}
}

void Instance::sendSignal(const QCborMap &signal) {
	if (_fakePeer) {
		_fakePeer->receive(signal);
		send(QCborMap{
			{ u"type"_q, u"message_sent"_q },
			{ u"call_id"_q, signal[u"call_id"_q] },
		});
	} else {
		_session->service()->sendCallSignal(signal);
	}
}

void Instance::requestIceServers(int64 callId) {
	if (_fakePeer) {
		proceed(callId, QCborArray());
	} else {
		_session->service()->requestIceServers(callId);
	}
}

void Instance::proceed(int64 callId, const QCborValue &servers) {
	const auto conversation = _session->conversation(_call->peerId());
	// Like Signal-Desktop, calls with people who aren't our contacts go
	// through the relay, so they don't learn our address.
	const auto hideIp = Core::AlwaysRelayCallsSetting()
		|| !conversation
		|| !conversation->contact;
	send(QCborMap{
		{ u"type"_q, u"proceed"_q },
		{ u"call_id"_q, callId },
		{ u"ice_servers"_q, servers.isArray() ? servers : QCborArray() },
		{ u"hide_ip"_q, hideIp },
	});
	if (!_call->incoming()) {
		send(QCborMap{
			{ u"type"_q, u"set_audio_enabled"_q },
			{ u"enabled"_q, !_call->muted() },
		});
		updateVideo();
	}
}

void Instance::answer(bool video) {
	if (!_call
		|| !_call->incoming()
		|| _call->state() != Call::State::Ringing) {
		return;
	}
	stopSound();
	_call->setState(Call::State::Connecting);
	send(QCborMap{
		{ u"type"_q, u"set_audio_enabled"_q },
		{ u"enabled"_q, !_call->muted() },
	});
	if (video) {
		_call->setCamera(true);
	} else {
		updateVideo();
	}
	send(QCborMap{
		{ u"type"_q, u"accept"_q },
		{ u"call_id"_q, _call->id() },
	});
}

void Instance::setMuted(bool muted) {
	if (!_call) {
		return;
	}
	// An incoming call only sends once it's answered.
	const auto answered = !_call->incoming()
		|| (_call->state() != Call::State::Starting
			&& _call->state() != Call::State::Ringing);
	if (answered) {
		send(QCborMap{
			{ u"type"_q, u"set_audio_enabled"_q },
			{ u"enabled"_q, !muted },
		});
	}
}

void Instance::setCamera(bool enabled) {
	if (!_media) {
		return;
	}
	_media->setCamera(enabled);
	updateVideo();
}

void Instance::setScreen(bool enabled) {
	if (!_media) {
		return;
	}
	_media->setScreen(enabled);
	send(QCborMap{
		{ u"type"_q, u"set_screen_share"_q },
		{ u"enabled"_q, enabled },
	});
	updateVideo();
}

void Instance::updateVideo() {
	if (!_call) {
		return;
	}
	const auto answered = !_call->incoming()
		|| (_call->state() != Call::State::Starting
			&& _call->state() != Call::State::Ringing);
	send(QCborMap{
		{ u"type"_q, u"set_video_enabled"_q },
		{ u"enabled"_q, answered && (_call->camera() || _call->screen()) },
	});
}

void Instance::record(const QString &event, crl::time duration) {
	_session->service()->recordCall(
		_call->peerId(),
		_call->id(),
		_call->video(),
		_call->incoming(),
		event,
		duration);
}

void Instance::callEnded(const QString &reason) {
	const auto reasonValue = ParseEndReason(reason);
	// Mirrors Signal-Desktop's endedReasonToEvent.
	const auto established = _call->establishedAt();
	record((reason == u"LocalHangup"_q)
			? u"hangup"_q
			: (reason == u"RemoteHangup"_q)
			? u"remote_hangup"_q
			: (reason == u"RemoteHangupAccepted"_q)
			? u"accepted"_q
			: u"missed"_q,
		established ? (crl::now() - established) : 0);
	const auto wasRinging = _call->incoming()
		&& _call->state() == Call::State::Ringing;
	_call->end(reasonValue);
	_media->setCamera(false);
	_media->setScreen(false);
	_media->setReceiving(false);
	if (wasRinging) {
		stopSound();
	} else {
		play(u"navigation-cancel"_q, false);
	}
	const auto callId = _call->id();
	base::call_delayed(kEndedShowDuration, this, [=] {
		destroyCall(callId);
	});
}

void Instance::destroyCall(int64 callId) {
	_offeredVideo.remove(callId);
	if (!_call || _call->id() != callId) {
		return;
	}
	_current = nullptr;
	_panel = nullptr;
	_media = nullptr;
	_call = nullptr;
}

void Instance::play(const QString &sound, bool loop) {
	if (!Core::CallSoundsSetting()) {
		return;
	} else if (!_player) {
		_audioOutput = std::make_unique<QAudioOutput>();
		_player = std::make_unique<QMediaPlayer>();
		_player->setAudioOutput(_audioOutput.get());
	}
	_audioOutput->setDevice(_devices->soundOutput());
	_player->stop();
	_player->setSource(QUrl(u"qrc:/gui/sounds/"_q + sound + u".ogg"_q));
	_player->setLoops(loop ? QMediaPlayer::Infinite : 1);
	_player->play();
}

void Instance::stopSound() {
	if (_player) {
		_player->stop();
	}
}

} // namespace Calls
