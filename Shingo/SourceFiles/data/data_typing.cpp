// This file is part of Shingo, a native Signal client.
#include "data/data_typing.h"

#include "core/core_service.h"

namespace Data {
namespace {

// Signal-Desktop's notifyTyping, bumpTyping and setTypingPauseTimer.
constexpr auto kShownFor = crl::time(15 * 1000);
constexpr auto kRefreshEvery = crl::time(10 * 1000);
constexpr auto kPauseAfter = crl::time(3 * 1000);

} // namespace

Typing::Typing(not_null<Core::Service*> service)
: _service(service)
, _expireTimer([=] { expire(); }) {
	_service->typingUpdates(
	) | rpl::on_next([=](const TypingUpdate &update) {
		apply(update);
	}, _lifetime);

	_service->messageAdded(
	) | rpl::on_next([=](const Message &message) {
		if (!message.outgoing) {
			remove(message.conversationId, message.author);
		}
	}, _lifetime);
}

std::vector<QString> Typing::typing(const QString &conversationId) const {
	auto result = std::vector<QString>();
	const auto i = _typers.find(conversationId);
	if (i != end(_typers)) {
		for (const auto &typer : i->second) {
			if (!ranges::contains(result, typer.sender)) {
				result.push_back(typer.sender);
			}
		}
	}
	return result;
}

rpl::producer<QString> Typing::changes() const {
	return _changes.events();
}

void Typing::apply(const TypingUpdate &update) {
	auto &typers = _typers[update.conversationId];
	const auto same = [&](const Typer &typer) {
		return (typer.sender == update.sender)
			&& (typer.device == update.device);
	};
	const auto i = ranges::find_if(typers, same);
	if (update.started) {
		const auto until = crl::now() + kShownFor;
		if (i != end(typers)) {
			i->until = until;
		} else {
			typers.push_back({
				.sender = update.sender,
				.device = update.device,
				.until = until,
			});
		}
	} else if (i != end(typers)) {
		typers.erase(i);
	}
	if (typers.empty()) {
		_typers.remove(update.conversationId);
	}
	scheduleExpire();
	_changes.fire_copy(update.conversationId);
}

void Typing::remove(const QString &conversationId, const QString &sender) {
	const auto i = _typers.find(conversationId);
	if (i == end(_typers)) {
		return;
	}
	const auto removed = ranges::remove(i->second, sender, &Typer::sender);
	if (removed == end(i->second)) {
		return;
	}
	i->second.erase(removed, end(i->second));
	if (i->second.empty()) {
		_typers.erase(i);
	}
	scheduleExpire();
	_changes.fire_copy(conversationId);
}

void Typing::expire() {
	const auto now = crl::now();
	auto changed = std::vector<QString>();
	for (auto i = begin(_typers); i != end(_typers);) {
		auto &typers = i->second;
		const auto removed = ranges::remove_if(typers, [&](const Typer &typer) {
			return typer.until <= now;
		});
		if (removed != end(typers)) {
			typers.erase(removed, end(typers));
			changed.push_back(i->first);
		}
		i = typers.empty() ? _typers.erase(i) : (i + 1);
	}
	scheduleExpire();
	for (const auto &id : changed) {
		_changes.fire_copy(id);
	}
}

void Typing::scheduleExpire() {
	auto next = crl::time(0);
	for (const auto &[id, typers] : _typers) {
		for (const auto &typer : typers) {
			if (!next || typer.until < next) {
				next = typer.until;
			}
		}
	}
	if (next) {
		_expireTimer.callOnce(std::max(next - crl::now(), crl::time(0)));
	} else {
		_expireTimer.cancel();
	}
}

void Typing::bump(const QString &conversationId) {
	auto &state = _sending[conversationId];
	if (!state) {
		state = std::make_unique<Sending>();
		state->refresh.setCallback([=] { send(conversationId, true); });
		state->pause.setCallback([=] {
			_sending[conversationId]->refresh.cancel();
			send(conversationId, false);
		});
	}
	if (!state->refresh.isActive()) {
		send(conversationId, true);
		state->refresh.callEach(kRefreshEvery);
	}
	state->pause.callOnce(kPauseAfter);
}

void Typing::sent(const QString &conversationId) {
	const auto i = _sending.find(conversationId);
	if (i != end(_sending)) {
		i->second->refresh.cancel();
		i->second->pause.cancel();
	}
}

void Typing::send(const QString &conversationId, bool started) {
	_service->sendTyping(conversationId, started);
}

} // namespace Data
