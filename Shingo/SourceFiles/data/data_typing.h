// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/timer.h"
#include "data/data_types.h"

namespace Core {
class Service;
} // namespace Core

namespace Data {

// Who's typing in which chat, and telling the others when we are. Mirrors
// Signal-Desktop's typing indicators (ts/models/conversations.preload.ts):
// someone shows as typing until they stop, their next message comes or
// 15 seconds pass without them typing on; we say we started at once and
// every 10 seconds while typing goes on, and that we stopped after a
// 3 second pause.
class Typing final {
public:
	explicit Typing(not_null<Core::Service*> service);

	// Who's typing in a chat, in the order they started.
	[[nodiscard]] std::vector<QString> typing(
		const QString &conversationId) const;
	// The chats whose typing changed.
	[[nodiscard]] rpl::producer<QString> changes() const;

	// The composer's text changed and isn't empty.
	void bump(const QString &conversationId);
	// A message went, which says we stopped by itself.
	void sent(const QString &conversationId);

private:
	struct Typer {
		QString sender;
		int device = 0;
		crl::time until = 0;
	};
	struct Sending {
		base::Timer refresh;
		base::Timer pause;
	};

	void apply(const TypingUpdate &update);
	void remove(const QString &conversationId, const QString &sender);
	void expire();
	void scheduleExpire();
	void send(const QString &conversationId, bool started);

	const not_null<Core::Service*> _service;
	base::flat_map<QString, std::vector<Typer>> _typers;
	base::Timer _expireTimer;
	base::flat_map<QString, std::unique_ptr<Sending>> _sending;
	rpl::event_stream<QString> _changes;
	rpl::lifetime _lifetime;

};

} // namespace Data
