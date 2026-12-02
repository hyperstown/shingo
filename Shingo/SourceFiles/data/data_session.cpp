// This file is part of Shingo, a native Signal client.
#include "data/data_session.h"

#include "core/core_service.h"
#include "media/media_files.h"
#include "media/media_player.h"
#include "media/media_probe.h"
#include "ui/userpic.h"

namespace Data {

Session::Session(not_null<Core::Service*> service)
: _service(service)
, _typing(service) {
	_service->conversationsLoaded(
	) | rpl::on_next([=](std::vector<Conversation> &&list) {
		_conversations = std::move(list);
		for (auto &conversation : _conversations) {
			prepare(conversation);
		}
		sort();
		_conversationsChanged.fire({});
	}, _lifetime);

	_service->conversationUpdates(
	) | rpl::on_next([=](Conversation &&conversation) {
		apply(std::move(conversation));
	}, _lifetime);

	_service->eventsHandled(
	) | rpl::filter([=] {
		return _sortPending;
	}) | rpl::on_next([=] {
		_sortPending = false;
		sort();
		_conversationsChanged.fire({});
	}, _lifetime);

	_service->loadConversations();
}

Session::~Session() = default;

not_null<Core::Service*> Session::service() const {
	return _service;
}

Media::AudioPlayer &Session::audio() {
	if (!_audio) {
		_audio = std::make_unique<Media::AudioPlayer>(_service);
	}
	return *_audio;
}

Media::Prober &Session::prober() {
	if (!_prober) {
		_prober = std::make_unique<Media::Prober>(_service);
	}
	return *_prober;
}

Typing &Session::typing() {
	return _typing;
}

const Typing &Session::typing() const {
	return _typing;
}

const std::vector<Conversation> &Session::conversations() const {
	return _conversations;
}

const Conversation *Session::conversation(const QString &id) const {
	const auto i = _indices.find(id);
	return (i != end(_indices)) ? &_conversations[i->second] : nullptr;
}

bool Session::isSelf(const QString &id) const {
	return !id.isEmpty() && (id == _service->account().aci);
}

QString Session::name(const QString &id) const {
	if (const auto conversation = this->conversation(id)) {
		return conversation->title;
	}
	return u"Unknown"_q;
}

QString Session::typingText(const QString &id) const {
	const auto typing = _typing.typing(id);
	const auto conversation = this->conversation(id);
	if (typing.empty()) {
		return QString();
	} else if (!conversation || !conversation->group) {
		return u"typing"_q;
	}
	const auto first = [&](int index) {
		return FirstName(name(typing[index]));
	};
	switch (typing.size()) {
	case 1: return u"%1 is typing"_q.arg(first(0));
	case 2: return u"%1 and %2 are typing"_q.arg(first(0), first(1));
	}
	return u"%1 people are typing"_q.arg(typing.size());
}

QImage Session::userpic(const QString &id, int size) const {
	const auto conversation = this->conversation(id);
	if (!conversation || conversation->avatar.isEmpty()) {
		return QImage();
	}
	auto &photo = _photos[id];
	if (photo.path != conversation->avatar) {
		photo = Photo{
			.path = conversation->avatar,
			.original = QImage::fromData(
				Media::ReadFile(conversation->avatar)),
		};
	}
	if (photo.original.isNull()) {
		return QImage();
	}
	auto &circle = photo.circles[size];
	if (circle.isNull()
		|| circle.devicePixelRatio() != style::DevicePixelRatio()) {
		circle = Ui::PrepareUserpic(photo.original, size);
	}
	return circle;
}

rpl::producer<int> Session::unreadCountValue() const {
	return _unreadCount.value();
}

rpl::producer<> Session::conversationsChanged() const {
	return _conversationsChanged.events();
}

rpl::producer<Conversation> Session::conversationUpdated() const {
	return _conversationUpdated.events();
}

void Session::setCallLinkNames(CallLinkNames names) {
	_callLinkNames = std::move(names);
}

void Session::callLinkName(
		const QString &url,
		Fn<void(std::optional<QString> name)> done) const {
	if (_callLinkNames) {
		_callLinkNames(url, std::move(done));
	} else {
		done(std::nullopt);
	}
}

void Session::prepare(Conversation &conversation) const {
	if (isSelf(conversation.id)) {
		conversation.title = u"Note to Self"_q;
	}
}

void Session::apply(Conversation conversation) {
	prepare(conversation);
	if (const auto i = _indices.find(conversation.id); i != end(_indices)) {
		_conversations[i->second] = conversation;
	} else {
		_indices.emplace(conversation.id, int(_conversations.size()));
		_conversations.push_back(conversation);
	}
	// Sorted once for a batch of updates, as catching up brings one for
	// each new message.
	if (_service->handlingEvents()) {
		_sortPending = true;
		_conversationUpdated.fire(std::move(conversation));
		return;
	}
	sort();
	_conversationUpdated.fire(std::move(conversation));
	_conversationsChanged.fire({});
}

void Session::sort() {
	// Pinned chats first, in their order, then the newest.
	ranges::stable_sort(_conversations, [](
			const Conversation &a,
			const Conversation &b) {
		if (a.pinned && b.pinned) {
			return a.pinned < b.pinned;
		} else if (a.pinned || b.pinned) {
			return a.pinned != 0;
		}
		return a.lastActivity > b.lastActivity;
	});
	_indices.clear();
	auto unread = 0;
	for (auto i = 0, count = int(_conversations.size()); i != count; ++i) {
		const auto &conversation = _conversations[i];
		_indices.emplace(conversation.id, i);
		if (!conversation.muted && !conversation.archived) {
			// A chat marked unread counts once, like in Telegram.
			unread += conversation.unread
				? conversation.unread
				: conversation.markedUnread
				? 1
				: 0;
		}
	}
	_unreadCount = unread;
}

QString FirstName(const QString &name) {
	const auto words = name.split(' ', Qt::SkipEmptyParts);
	return words.isEmpty() ? name : words.front();
}

} // namespace Data
