// This file is part of Shingo, a native Signal client.
//
// Call links, mirroring Signal-Desktop's CallingClass (calling.preload.ts):
// making them, asking the call server about them and joining their calls,
// which then go on like a group's.
#include "calls/calls_instance.h"

#include "calls/calls_api.h"
#include "calls/calls_group_call.h"
#include "calls/calls_group_panel.h"
#include "core/core_service.h"
#include "data/data_session.h"

#include <QtCore/QCborArray>
#include <QtCore/QCborMap>
#include <QtCore/QCborValue>
#include <QtCore/QUrl>
#include <QtCore/QUrlQuery>
#include <QtCore/QUuid>

namespace Calls {
namespace {

constexpr auto kStatusOk = 200;

// Answered by the calls library right away, see calls/src/links.rs.
[[nodiscard]] QCborMap Query(const QCborMap &query) {
	const auto bytes = query.toCborValue().toCbor();
	const auto buffer = shingo_calls_query(
		reinterpret_cast<const uint8_t*>(bytes.constData()),
		size_t(bytes.size()));
	const auto result = QCborValue::fromCbor(QByteArray(
		reinterpret_cast<const char*>(buffer.data),
		qsizetype(buffer.len))).toMap();
	shingo_calls_buffer_free(buffer);
	return result;
}

[[nodiscard]] QString ConversationIdOf(const Data::CallLink &link) {
	return u"link:"_q + link.roomId;
}

} // namespace

bool Instance::IsCallLinkUrl(const QString &url) {
	const auto parsed = QUrl(url);
	const auto path = parsed.path();
	return (parsed.scheme() == u"https"_q || parsed.scheme() == u"sgnl"_q)
		&& (parsed.host() == u"signal.link"_q)
		&& (path == u"/call"_q || path == u"/call/"_q);
}

std::optional<Data::CallLink> Instance::ParseCallLink(const QString &url) {
	if (!IsCallLinkUrl(url)) {
		return std::nullopt;
	}
	const auto key = QUrlQuery(
		QUrl(url).fragment()).queryItemValue(u"key"_q);
	const auto reply = Query(QCborMap{
		{ u"type"_q, u"parse_call_link"_q },
		{ u"key"_q, key },
	});
	if (!reply[u"root_key"_q].isByteArray()) {
		return std::nullopt;
	}
	return Data::CallLink{
		.roomId = reply[u"room_id"_q].toString(),
		.rootKey = reply[u"root_key"_q].toByteArray(),
	};
}

QString Instance::CallLinkUrl(const Data::CallLink &link) {
	const auto key = Query(QCborMap{
		{ u"type"_q, u"format_call_link"_q },
		{ u"root_key"_q, link.rootKey },
	})[u"key"_q].toString();
	return key.isEmpty()
		? QString()
		: (u"https://signal.link/call/#key="_q + key);
}

const std::vector<Data::CallLink> &Instance::callLinks() const {
	return _callLinks;
}

rpl::producer<> Instance::callLinksChanges() const {
	return _callLinksChanges.events();
}

const Data::CallLink *Instance::callLink(const QString &roomId) const {
	const auto i = ranges::find(_callLinks, roomId, &Data::CallLink::roomId);
	return (i != end(_callLinks)) ? &*i : nullptr;
}

void Instance::applyCallLinks(std::vector<Data::CallLink> links) {
	_callLinks = std::move(links);
	_callLinksChanges.fire({});
	// Links our other devices made come with their keys only; like
	// Signal-Desktop's onCallLinkUpdateSync, the call server tells the rest.
	for (const auto &link : _callLinks) {
		if (link.restrictions.isEmpty()
			&& _linksRead.emplace(link.roomId).second) {
			const auto roomId = link.roomId;
			readCallLink(link, [=](LinkResult result) {
				if (!result.status) {
					_linksRead.remove(roomId);
				}
			});
		}
	}
}

Data::CallLink Instance::applyCallLinkState(
		Data::CallLink link,
		const QCborMap &state) {
	link.name = state[u"name"_q].toString();
	link.restrictions = state[u"restrictions"_q].toString();
	link.revoked = state[u"revoked"_q].toBool();
	link.expiration = uint64(state[u"expiration"_q].toInteger());
	if (const auto key = state[u"root_key"_q]; key.isByteArray()) {
		link.rootKey = key.toByteArray();
	}
	return link;
}

void Instance::keepCallLink(const Data::CallLink &link) {
	const auto known = callLink(link.roomId);
	if (!known) {
		return;
	}
	auto kept = link;
	if (kept.adminKey.isEmpty()) {
		kept.adminKey = known->adminKey;
	}
	if (kept != *known) {
		_session->service()->saveCallLink(kept, false);
	}
}

void Instance::callLinkAuth(
		const Data::CallLink &link,
		bool create,
		Fn<void(LinkAuth)> done) {
	auto &waiting = _linkAuthRequests[std::make_pair(link.roomId, create)];
	waiting.push_back(std::move(done));
	if (waiting.size() == 1) {
		_session->service()->requestCallLinkAuth(
			link.roomId,
			link.rootKey,
			create);
	}
}

void Instance::callLinkRequest(
		QCborMap command,
		Fn<void(int status, QCborMap state)> done) {
	const auto requestId = ++_linkRequestId;
	_linkRequests.emplace(requestId, std::move(done));
	command[u"request_id"_q] = qint64(requestId);
	command[u"sfu_url"_q] = CallServerUrl();
	send(command);
}

bool Instance::handleLinkEvent(const QString &type, const QCborMap &event) {
	if (type != u"call_link_result"_q) {
		return false;
	}
	const auto requestId = uint32(event[u"request_id"_q].toInteger());
	if (const auto done = _linkRequests.take(requestId)) {
		(*done)(int(event[u"status"_q].toInteger()), event[u"state"_q].toMap());
	}
	return true;
}

bool Instance::handleLinkCoreEvent(const QString &type, const QCborMap &event) {
	if (type != u"call_link_auth"_q) {
		return false;
	}
	const auto key = std::make_pair(
		event[u"room_id"_q].toString(),
		event[u"create"_q].toBool());
	if (const auto waiting = _linkAuthRequests.take(key)) {
		const auto auth = LinkAuth{
			.presentation = event[u"presentation"_q].toByteArray(),
			.publicParams = event[u"public_params"_q].toByteArray(),
			.endorsementKey = event[u"endorsement_key"_q].toByteArray(),
		};
		for (const auto &done : *waiting) {
			done(auth);
		}
	}
	return true;
}

void Instance::createCallLink(Fn<void(LinkResult)> done) {
	const auto made = Query(QCborMap{
		{ u"type"_q, u"generate_call_link"_q },
	});
	// Like Signal-Desktop's, new links let people in once we approve.
	const auto link = Data::CallLink{
		.roomId = made[u"room_id"_q].toString(),
		.rootKey = made[u"root_key"_q].toByteArray(),
		.adminKey = made[u"admin_key"_q].toByteArray(),
		.restrictions = u"admin_approval"_q,
	};
	if (_fakeGroup) {
		_session->service()->saveCallLink(link, false);
		done({ .status = kStatusOk, .link = link });
		return;
	} else if (!_calls || link.rootKey.isEmpty()) {
		done({});
		return;
	}
	callLinkAuth(link, true, [=](LinkAuth auth) {
		if (auth.presentation.isEmpty()) {
			done({});
			return;
		}
		callLinkRequest(QCborMap{
			{ u"type"_q, u"create_call_link"_q },
			{ u"presentation"_q, auth.presentation },
			{ u"root_key"_q, link.rootKey },
			{ u"admin_key"_q, link.adminKey },
			{ u"public_params"_q, auth.publicParams },
			{ u"restrictions"_q, link.restrictions },
		}, [=](int status, QCborMap state) {
			if (status != kStatusOk) {
				done({ .status = status });
				return;
			}
			// The server's key: a new link's has its epoch now.
			const auto created = applyCallLinkState(link, state);
			_session->service()->saveCallLink(created, true);
			done({ .status = status, .link = created });
		});
	});
}

void Instance::readCallLink(
		const Data::CallLink &link,
		Fn<void(LinkResult)> done) {
	if (_fakeGroup) {
		auto read = link;
		if (read.restrictions.isEmpty()) {
			read.restrictions = u"none"_q;
		}
		done({ .status = kStatusOk, .link = read });
		return;
	} else if (!_calls) {
		done({ .link = link });
		return;
	}
	callLinkAuth(link, false, [=](LinkAuth auth) {
		if (auth.presentation.isEmpty()) {
			done({ .link = link });
			return;
		}
		callLinkRequest(QCborMap{
			{ u"type"_q, u"read_call_link"_q },
			{ u"auth"_q, auth.presentation },
			{ u"root_key"_q, link.rootKey },
		}, [=](int status, QCborMap state) {
			auto result = LinkResult{ .status = status, .link = link };
			if (status == kStatusOk) {
				result.link = applyCallLinkState(link, state);
				keepCallLink(result.link);
			}
			done(result);
		});
	});
}

void Instance::readCallLinkName(
		const QString &url,
		Fn<void(std::optional<QString> name)> done) {
	const auto link = ParseCallLink(url);
	if (!link) {
		done(std::nullopt);
		return;
	}
	readCallLink(*link, [=](LinkResult result) {
		const auto ok = (result.status == kStatusOk) && !result.link.revoked;
		done(ok ? std::make_optional(result.link.name) : std::nullopt);
	});
}

void Instance::updateCallLink(
		const Data::CallLink &link,
		std::optional<QString> name,
		std::optional<bool> approval,
		Fn<void(LinkResult)> done) {
	const auto restrictions = approval
		? std::make_optional(*approval
			? u"admin_approval"_q
			: u"none"_q)
		: std::nullopt;
	if (_fakeGroup) {
		auto updated = link;
		updated.name = name.value_or(link.name);
		updated.restrictions = restrictions.value_or(link.restrictions);
		keepCallLink(updated);
		done({ .status = kStatusOk, .link = updated });
		return;
	} else if (!_calls || link.adminKey.isEmpty()) {
		done({ .link = link });
		return;
	}
	callLinkAuth(link, false, [=](LinkAuth auth) {
		if (auth.presentation.isEmpty()) {
			done({ .link = link });
			return;
		}
		auto command = QCborMap{
			{ u"type"_q, u"update_call_link"_q },
			{ u"auth"_q, auth.presentation },
			{ u"root_key"_q, link.rootKey },
			{ u"admin_key"_q, link.adminKey },
		};
		if (name) {
			command[u"name"_q] = *name;
		}
		if (restrictions) {
			command[u"restrictions"_q] = *restrictions;
		}
		callLinkRequest(command, [=](int status, QCborMap state) {
			auto result = LinkResult{ .status = status, .link = link };
			if (status == kStatusOk) {
				result.link = applyCallLinkState(link, state);
				keepCallLink(result.link);
			}
			done(result);
		});
	});
}

void Instance::deleteCallLink(
		const Data::CallLink &link,
		Fn<void(bool)> done) {
	const auto forget = [=] {
		_session->service()->deleteCallLink(link.roomId);
		done(true);
	};
	if (link.adminKey.isEmpty() || _fakeGroup) {
		forget();
		return;
	} else if (!_calls) {
		done(false);
		return;
	}
	callLinkAuth(link, false, [=](LinkAuth auth) {
		if (auth.presentation.isEmpty()) {
			done(false);
			return;
		}
		callLinkRequest(QCborMap{
			{ u"type"_q, u"delete_call_link"_q },
			{ u"auth"_q, auth.presentation },
			{ u"root_key"_q, link.rootKey },
			{ u"admin_key"_q, link.adminKey },
		}, [=](int status, QCborMap) {
			if (status == kStatusOk) {
				forget();
			} else {
				done(false);
			}
		});
	});
}

void Instance::joinCallLink(const Data::CallLink &link) {
	const auto conversationId = ConversationIdOf(link);
	if (_call) {
		showPanel();
		return;
	} else if (_groupCall) {
		if (_groupCall->conversationId() == conversationId) {
			_groupPanel->showAndActivate();
		}
		return;
	} else if (!_calls && !_fakeGroup) {
		return;
	}
	// Ours have the admin key, which lets us approve who comes.
	const auto known = callLink(link.roomId);
	auto joining = known ? *known : link;
	if (known && joining.name.isEmpty()) {
		joining.name = link.name;
	}
	createGroupCall(conversationId, false, joining);
	const auto call = _groupCall.get();
	_groupPanel->showAndActivate();
	if (_fakeGroup) {
		fakeGroupJoin();
		if (!joining.adminKey.isEmpty()) {
			const auto waiting = ranges::find_if(
				_session->conversations(),
				[&](const Data::Conversation &conversation) {
					return !conversation.group
						&& !_session->isSelf(conversation.id);
				});
			if (waiting != end(_session->conversations())) {
				call->setPending({ waiting->id });
			}
		}
		return;
	}
	call->setState(GroupCall::State::Connecting);
	callLinkAuth(joining, false, [=](LinkAuth auth) {
		if (_groupCall.get() != call
			|| call->state() == GroupCall::State::Ended) {
			return;
		} else if (auth.presentation.isEmpty()) {
			groupCallEnded();
			return;
		}
		send(QCborMap{
			{ u"type"_q, u"create_call_link_call"_q },
			{ u"sfu_url"_q, CallServerUrl() },
			{ u"endorsement_key"_q, auth.endorsementKey },
			{ u"auth"_q, auth.presentation },
			{ u"root_key"_q, joining.rootKey },
			{ u"admin_key"_q, joining.adminKey.isEmpty()
				? QCborValue(QCborValue::Null)
				: QCborValue(joining.adminKey) },
		});
	});
}

void Instance::applyLinkPeek(const QCborMap &info) {
	const auto call = _groupCall.get();
	if (!call || !call->callLink()) {
		return;
	}
	const auto peek = Peek{
		.count = int(info[u"devices"_q].toArray().size()),
		.eraId = info[u"era_id"_q].toString(),
		.callId = info[u"call_id"_q].toInteger(),
	};
	_peeks[call->conversationId()] = peek;
	if (!peek.eraId.isEmpty()) {
		call->setEraId(peek.eraId);
	}
	if (const auto state = info[u"call_link"_q]; state.isMap()) {
		const auto updated = applyCallLinkState(
			*call->callLink(),
			state.toMap());
		if (updated != *call->callLink()) {
			call->setCallLink(updated);
			keepCallLink(updated);
		}
	}
	const auto link = *call->callLink();
	if (!link.adminKey.isEmpty()) {
		auto pending = std::vector<QString>();
		for (const auto &value : info[u"pending_devices"_q].toArray()) {
			const auto user = value.toMap()[u"user_id"_q];
			if (!user.isByteArray()) {
				continue;
			}
			const auto aci = AciOf(user.toByteArray());
			if (!ranges::contains(pending, aci)) {
				pending.push_back(aci);
			}
		}
		call->setPending(std::move(pending));
	}
	// Like Signal-Desktop's updateCallHistoryForAdhocCall.
	if (call->state() != GroupCall::State::Joined && peek.count > 0) {
		recordCallLinkCall(link.roomId, peek.callId, u"started"_q);
	}
	_peekUpdates.fire_copy(call->conversationId());
}

void Instance::callLinkJoined() {
	const auto call = _groupCall.get();
	call->updateSent = true;
	const auto link = *call->callLink();
	const auto i = _peeks.find(call->conversationId());
	recordCallLinkCall(
		link.roomId,
		(i != end(_peeks)) ? i->second.callId : 0,
		u"accepted"_q);
	// Like Signal-Desktop, a link we joined stays in the list of calls.
	if (!callLink(link.roomId)) {
		_session->service()->saveCallLink(link, false);
	}
}

void Instance::recordCallLinkCall(
		const QString &roomId,
		int64 callId,
		const QString &event) {
	if (!callId
		|| !_recordedLinkCalls.emplace(roomId, callId, event).second) {
		return;
	}
	_session->service()->recordCallLinkCall(roomId, callId, event);
}

} // namespace Calls
