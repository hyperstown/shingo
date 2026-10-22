// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"

namespace Core {
class Service;
} // namespace Core

namespace Data {

// The conversation list as the UI shows it, newest activity first.
class Session final {
public:
	explicit Session(not_null<Core::Service*> service);

	[[nodiscard]] not_null<Core::Service*> service() const;

	[[nodiscard]] const std::vector<Conversation> &conversations() const;
	[[nodiscard]] const Conversation *conversation(const QString &id) const;
	[[nodiscard]] rpl::producer<> conversationsChanged() const;
	[[nodiscard]] rpl::producer<Conversation> conversationUpdated() const;

private:
	void apply(Conversation conversation);
	void sort();

	const not_null<Core::Service*> _service;
	std::vector<Conversation> _conversations;
	rpl::event_stream<> _conversationsChanged;
	rpl::event_stream<Conversation> _conversationUpdated;
	rpl::lifetime _lifetime;

};

} // namespace Data
