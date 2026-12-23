// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"

#include <QtCore/QObject>

namespace Data {
class Session;
} // namespace Data

namespace Window {

// Desktop notifications for incoming messages and reactions to ours,
// through the freedesktop.org notification service: one per chat,
// replaced by newer messages and closed once the chat is read. Plasma's
// inline replies send right away.
// With the cooldown on, a busy chat notifies once per cooldown, unless a
// message mentions us or replies to us. While catching up on what came
// when we were away, like Signal-Desktop, only the newest one notifies,
// once it's done.
class Notifications final : public QObject {
	Q_OBJECT

public:
	// `shown` gives the chat the user is looking at, empty if none.
	Notifications(
		not_null<Data::Session*> session,
		Fn<QString()> shown);
	~Notifications();

	// The user clicked a notification of this chat.
	[[nodiscard]] rpl::producer<QString> activations() const;

private Q_SLOTS:
	void actionInvoked(uint id, const QString &action);
	void activationToken(uint id, const QString &token);
	void notificationReplied(uint id, const QString &text);
	void notificationClosed(uint id, uint reason);

private:
	void handle(const Data::Message &message);
	void handle(const Data::Reacted &reacted);
	void setCatchingUp(bool catchingUp);
	[[nodiscard]] bool takeChatTurn(const Data::Message &message);
	void show(const QString &conversationId, const Data::Message &message);
	void close(const QString &conversationId);
	[[nodiscard]] QString imagePath(const QString &peerId) const;
	[[nodiscard]] bool takeSoundTurn();
	void playSoundOurselves();

	const not_null<Data::Session*> _session;
	const Fn<QString()> _shown;
	QStringList _capabilities;
	QString _soundPath;
	QString _iconPath;

	base::flat_map<QString, uint> _ids;
	// Chats whose notification is on its way to the server, with the
	// newer message that has to replace it once it's there.
	base::flat_map<QString, std::optional<Data::Message>> _pending;
	crl::time _lastSound = 0;
	// Until the server has sent everything it kept for us.
	bool _catchingUp = true;
	std::optional<Data::Message> _held;
	// When each chat last notified, while the cooldown is on.
	base::flat_map<QString, crl::time> _notified;

	rpl::event_stream<QString> _activations;
	rpl::lifetime _lifetime;

};

} // namespace Window
