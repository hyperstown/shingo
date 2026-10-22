// This file is part of Shingo, a native Signal client.
#include "data/data_session.h"

#include "core/core_service.h"

namespace Data {

Session::Session(not_null<Core::Service*> service)
: _service(service) {
	_service->conversationsLoaded(
	) | rpl::on_next([=](std::vector<Conversation> &&list) {
		_conversations = std::move(list);
		sort();
		_conversationsChanged.fire({});
	}, _lifetime);

	_service->conversationUpdates(
	) | rpl::on_next([=](Conversation &&conversation) {
		apply(std::move(conversation));
	}, _lifetime);

	_service->loadConversations();
}

not_null<Core::Service*> Session::service() const {
	return _service;
}

const std::vector<Conversation> &Session::conversations() const {
	return _conversations;
}

const Conversation *Session::conversation(const QString &id) const {
	const auto i = ranges::find(_conversations, id, &Conversation::id);
	return (i != end(_conversations)) ? &*i : nullptr;
}

rpl::producer<> Session::conversationsChanged() const {
	return _conversationsChanged.events();
}

rpl::producer<Conversation> Session::conversationUpdated() const {
	return _conversationUpdated.events();
}

void Session::apply(Conversation conversation) {
	const auto i = ranges::find(
		_conversations,
		conversation.id,
		&Conversation::id);
	if (i != end(_conversations)) {
		*i = conversation;
	} else {
		_conversations.push_back(conversation);
	}
	sort();
	_conversationUpdated.fire(std::move(conversation));
	_conversationsChanged.fire({});
}

void Session::sort() {
	ranges::stable_sort(
		_conversations,
		ranges::greater(),
		&Conversation::lastActivity);
}

} // namespace Data
