// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"
#include "data/data_typing.h"

namespace Core {
class Service;
} // namespace Core

namespace Media {
class AudioPlayer;
class Prober;
} // namespace Media

namespace Data {

// Every conversation and contact the core knows, newest activity first.
// The chat list shows the ones with activity; the rest are there for
// names and avatars of group members.
class Session final {
public:
	explicit Session(not_null<Core::Service*> service);
	~Session();

	[[nodiscard]] not_null<Core::Service*> service() const;
	[[nodiscard]] Typing &typing();
	[[nodiscard]] const Typing &typing() const;
	[[nodiscard]] Media::AudioPlayer &audio();
	[[nodiscard]] Media::Prober &prober();

	[[nodiscard]] const std::vector<Conversation> &conversations() const;
	[[nodiscard]] const Conversation *conversation(const QString &id) const;
	[[nodiscard]] bool isSelf(const QString &id) const;
	[[nodiscard]] QString name(const QString &id) const;
	// Who's typing in a chat, as its header and the chat list say it:
	// "typing", or who in a group; empty when no one is.
	[[nodiscard]] QString typingText(const QString &id) const;

	// The avatar cut to a circle of `size` logical pixels, null if the
	// conversation has none.
	[[nodiscard]] QImage userpic(const QString &id, int size) const;

	// Unread messages in chats that aren't muted or archived.
	[[nodiscard]] rpl::producer<int> unreadCountValue() const;

	[[nodiscard]] rpl::producer<> conversationsChanged() const;
	[[nodiscard]] rpl::producer<Conversation> conversationUpdated() const;

	// A signal.link/call link's name from the call server, for its
	// preview: nullopt when it's gone. The calls answer it.
	using CallLinkNames = Fn<void(
		const QString &url,
		Fn<void(std::optional<QString> name)> done)>;
	void setCallLinkNames(CallLinkNames names);
	void callLinkName(
		const QString &url,
		Fn<void(std::optional<QString> name)> done) const;

private:
	struct Photo {
		QString path;
		QImage original;
		base::flat_map<int, QImage> circles;
	};

	void apply(Conversation conversation);
	void prepare(Conversation &conversation) const;
	void sort();

	const not_null<Core::Service*> _service;
	std::vector<Conversation> _conversations;
	base::flat_map<QString, int> _indices;
	bool _sortPending = false;
	mutable base::flat_map<QString, Photo> _photos;
	rpl::variable<int> _unreadCount = 0;
	rpl::event_stream<> _conversationsChanged;
	rpl::event_stream<Conversation> _conversationUpdated;
	CallLinkNames _callLinkNames;
	Typing _typing;
	std::unique_ptr<Media::AudioPlayer> _audio;
	std::unique_ptr<Media::Prober> _prober;
	rpl::lifetime _lifetime;

};

// The first word of a name, for "You:" and "Alice is typing".
[[nodiscard]] QString FirstName(const QString &name);

} // namespace Data
