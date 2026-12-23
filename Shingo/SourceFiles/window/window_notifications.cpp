// This file is part of Shingo, a native Signal client.
#include "window/window_notifications.h"

#include "base/invoke_queued.h"
#include "core/core_service.h"
#include "core/flavor.h"
#include "core/settings.h"
#include "data/data_session.h"
#include "data/data_text.h"
#include "media/media_prepare.h"
#include "ui/logo.h"
#include "ui/painter.h"
#include "ui/userpic.h"

#include <QtCore/QCoreApplication>
#include <QtCore/QCryptographicHash>
#include <QtCore/QDir>
#include <QtCore/QFile>
#include <QtCore/QProcess>
#include <QtCore/QUrl>
#include <QtDBus/QDBusConnection>
#include <QtDBus/QDBusMessage>
#include <QtDBus/QDBusPendingCallWatcher>
#include <QtDBus/QDBusPendingReply>

namespace Window {
namespace {

const auto kService = u"org.freedesktop.Notifications"_q;
const auto kPath = u"/org/freedesktop/Notifications"_q;
const auto kInterface = kService;

// Messages arriving together, like when catching up, chime once.
constexpr auto kSoundInterval = crl::time(2000);

// The size images are rendered at for the notification server.
constexpr auto kImageSize = 96;

[[nodiscard]] QString AttachmentLabel(const Data::Attachment &attachment) {
	using Kind = Data::AttachmentKind;
	switch (attachment.kind) {
	case Kind::Image: return u"Photo"_q;
	case Kind::Gif: return u"GIF"_q;
	case Kind::Sticker: return u"Sticker"_q;
	case Kind::Video: return u"Video"_q;
	case Kind::Voice: return u"Voice message"_q;
	default: return attachment.fileName.isEmpty()
		? u"File"_q
		: attachment.fileName;
	}
}

[[nodiscard]] bool MentionsUs(
		not_null<Data::Session*> session,
		const Data::Message &message) {
	return ranges::any_of(
		message.bodyRanges,
		[&](const Data::BodyRange &range) {
			return session->isSelf(range.mention);
		});
}

[[nodiscard]] bool RepliesToUs(
		not_null<Data::Session*> session,
		const Data::Message &message) {
	return message.quote && session->isSelf(message.quote->author);
}

// Mirrors Signal-Desktop's isAllowedByConversation (maybeNotify.preload.ts):
// what a message needs to notify from a muted chat.
[[nodiscard]] bool ComesThrough(
		not_null<Data::Session*> session,
		const Data::Conversation &conversation,
		const Data::Message &message) {
	return !conversation.muted
		|| (conversation.group
			&& ((conversation.notifyMentions && MentionsUs(session, message))
				|| (conversation.notifyReplies
					&& RepliesToUs(session, message))));
}

[[nodiscard]] QString MessageText(
		not_null<Data::Session*> session,
		const Data::Message &message) {
	if (message.viewOnce) {
		return Data::ViewOnceLabel(message);
	} else if (!message.body.isEmpty()) {
		return Data::PlainText(session, Data::MessageText(message), true);
	} else if (!message.attachments.empty()) {
		return AttachmentLabel(message.attachments.front());
	}
	return u"New message"_q;
}

// Notification servers need files, not resources.
[[nodiscard]] QString ExtractResource(const QString &resource, const QString &name) {
	QDir().mkpath(Media::TemporaryDir());
	const auto path = Media::TemporaryDir() + name;
	if (!QFile::exists(path)) {
		QFile::copy(resource, path);
	}
	return path;
}

[[nodiscard]] QString SaveImage(const QImage &image, const QString &name) {
	const auto dir = Media::TemporaryDir() + u"notifications/"_q;
	QDir().mkpath(dir);
	const auto path = dir + name + u".png"_q;
	image.save(path, "PNG");
	return path;
}

} // namespace

Notifications::Notifications(
	not_null<Data::Session*> session,
	Fn<QString()> shown)
: _session(session)
, _shown(std::move(shown))
, _soundPath(ExtractResource(
	u":/gui/sounds/notification.ogg"_q,
	u"notification.ogg"_q))
, _iconPath(SaveImage(Ui::Logo(kImageSize), u"shingo"_q)) {
	auto bus = QDBusConnection::sessionBus();
	const auto connect = [&](const QString &name, const char *slot) {
		bus.connect(kService, kPath, kInterface, name, this, slot);
	};
	connect(u"ActionInvoked"_q, SLOT(actionInvoked(uint,QString)));
	connect(u"ActivationToken"_q, SLOT(activationToken(uint,QString)));
	connect(u"NotificationReplied"_q, SLOT(notificationReplied(uint,QString)));
	connect(u"NotificationClosed"_q, SLOT(notificationClosed(uint,uint)));

	const auto capabilities = new QDBusPendingCallWatcher(
		bus.asyncCall(QDBusMessage::createMethodCall(
			kService,
			kPath,
			kInterface,
			u"GetCapabilities"_q)),
		this);
	QObject::connect(
		capabilities,
		&QDBusPendingCallWatcher::finished,
		this,
		[=](QDBusPendingCallWatcher *watcher) {
			watcher->deleteLater();
			const auto reply = QDBusPendingReply<QStringList>(*watcher);
			if (reply.isValid()) {
				_capabilities = reply.value();
			}
		});

	const auto service = _session->service();
	service->messageAdded(
	) | rpl::on_next([=](const Data::Message &message) {
		// The chat's own update comes right after, with its name.
		InvokeQueued(this, [=] { handle(message); });
	}, _lifetime);

	service->reacted(
	) | rpl::on_next([=](const Data::Reacted &reacted) {
		InvokeQueued(this, [=] { handle(reacted); });
	}, _lifetime);

	service->connectionStateValue(
	) | rpl::on_next([=](Data::ConnectionState state) {
		// After the messages that came before it, queued like them.
		InvokeQueued(this, [=] {
			setCatchingUp(state != Data::ConnectionState::Online);
		});
	}, _lifetime);

	_session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return !conversation.unread && !conversation.unreadReactions;
	}) | rpl::on_next([=](const Data::Conversation &conversation) {
		_notified.remove(conversation.id);
		close(conversation.id);
	}, _lifetime);
}

Notifications::~Notifications() {
	for (const auto &[conversationId, id] : _ids) {
		auto call = QDBusMessage::createMethodCall(
			kService,
			kPath,
			kInterface,
			u"CloseNotification"_q);
		call << id;
		QDBusConnection::sessionBus().call(call, QDBus::NoBlock);
	}
}

rpl::producer<QString> Notifications::activations() const {
	return _activations.events();
}

void Notifications::handle(const Data::Message &message) {
	if (message.outgoing
		|| message.deleted
		|| (message.service && !message.alert)
		|| !Core::NotificationsSetting()) {
		return;
	}
	const auto conversation = _session->conversation(message.conversationId);
	if ((conversation
			&& (!conversation->unread
				|| !ComesThrough(_session, *conversation, message)))
		|| _shown() == message.conversationId) {
		return;
	} else if (_catchingUp) {
		_held = message;
		return;
	} else if (takeChatTurn(message)) {
		show(message.conversationId, message);
	}
}

// Signal-Desktop's maybeNotify for reactions to our messages, shown like
// a message from whoever reacted: not for the chat looked at, a muted one,
// or while catching up.
void Notifications::handle(const Data::Reacted &reacted) {
	if (!Core::NotificationsSetting() || _catchingUp) {
		return;
	}
	const auto conversation = _session->conversation(reacted.conversationId);
	if ((conversation
			&& (conversation->muted || !conversation->unreadReactions))
		|| _shown() == reacted.conversationId) {
		return;
	}
	auto message = Data::Message();
	message.id = reacted.message.id;
	message.conversationId = reacted.conversationId;
	message.author = reacted.reactor;
	message.sentAt = reacted.message.sentAt;
	message.body = u"Reacted %1 to: %2"_q.arg(
		reacted.emoji,
		MessageText(_session, reacted.message));
	if (takeChatTurn(message)) {
		show(message.conversationId, message);
	}
}

void Notifications::setCatchingUp(bool catchingUp) {
	if (_catchingUp == catchingUp) {
		return;
	}
	_catchingUp = catchingUp;
	// Checked again: what came after it may have read it on the phone.
	if (const auto held = catchingUp ? std::nullopt : base::take(_held)) {
		handle(*held);
	}
}

bool Notifications::takeChatTurn(const Data::Message &message) {
	if (!Core::NotificationCooldownSetting()) {
		return true;
	}
	const auto now = crl::now();
	const auto cooldown = Core::NotificationCooldownTimeSetting()
		* crl::time(1000);
	const auto i = _notified.find(message.conversationId);
	if (i != end(_notified)
		&& now - i->second < cooldown
		&& !MentionsUs(_session, message)
		&& !RepliesToUs(_session, message)) {
		return false;
	}
	_notified[message.conversationId] = now;
	return true;
}

void Notifications::show(
		const QString &conversationId,
		const Data::Message &message) {
	if (const auto i = _pending.find(conversationId); i != end(_pending)) {
		i->second = message;
		return;
	}
	const auto preview = Core::NotificationPreviewSetting();
	const auto conversation = _session->conversation(conversationId);
	const auto group = conversation && conversation->group;
	const auto text = MessageText(_session, message);
	const auto summary = !preview
		? Core::AppName()
		: _session->name(conversationId);
	auto body = !preview
		? u"New message"_q
		: (group && !message.service)
		? (_session->name(message.author) + u": "_q + text)
		: text;
	if (_capabilities.contains(u"body-markup"_q)) {
		body = body.toHtmlEscaped();
	}

	auto actions = QStringList{
		u"default"_q,
		u"Open"_q,
		u"mark-read"_q,
		u"Mark as Read"_q,
	};
	if (_capabilities.contains(u"inline-reply"_q)
		&& conversation
		&& conversation->canWrite()
		&& !_session->service()->unlinked()) {
		actions << u"inline-reply"_q << u"Reply"_q;
	}
	auto hints = QVariantMap{
		{ u"desktop-entry"_q, Core::AppId() },
		{ u"category"_q, u"im.received"_q },
		{ u"x-kde-reply-placeholder-text"_q, u"Reply…"_q },
	};
	if (preview) {
		hints.insert(u"image-path"_q, imagePath(group
			? conversationId
			: message.author));
	}
	if (Core::NotificationSoundSetting() && takeSoundTurn()) {
		if (_capabilities.contains(u"sound"_q)) {
			hints.insert(u"sound-file"_q, _soundPath);
		} else {
			hints.insert(u"suppress-sound"_q, true);
			playSoundOurselves();
		}
	} else {
		hints.insert(u"suppress-sound"_q, true);
	}

	const auto i = _ids.find(conversationId);
	auto call = QDBusMessage::createMethodCall(
		kService,
		kPath,
		kInterface,
		u"Notify"_q);
	call << Core::AppName()
		<< ((i != end(_ids)) ? i->second : uint(0))
		<< QUrl::fromLocalFile(_iconPath).toString()
		<< summary
		<< body
		<< actions
		<< hints
		<< int(-1);
	_pending.emplace(conversationId, std::nullopt);
	const auto watcher = new QDBusPendingCallWatcher(
		QDBusConnection::sessionBus().asyncCall(call),
		this);
	QObject::connect(
		watcher,
		&QDBusPendingCallWatcher::finished,
		this,
		[=](QDBusPendingCallWatcher *watcher) {
			watcher->deleteLater();
			auto queued = std::optional<Data::Message>();
			if (const auto i = _pending.find(conversationId)
				; i != end(_pending)) {
				queued = std::move(i->second);
				_pending.erase(i);
			}
			const auto reply = QDBusPendingReply<uint>(*watcher);
			if (reply.isValid()) {
				_ids[conversationId] = reply.value();
			}
			if (queued) {
				show(conversationId, *queued);
			}
		});
}

void Notifications::close(const QString &conversationId) {
	const auto i = _ids.find(conversationId);
	if (i == end(_ids)) {
		return;
	}
	auto call = QDBusMessage::createMethodCall(
		kService,
		kPath,
		kInterface,
		u"CloseNotification"_q);
	call << i->second;
	QDBusConnection::sessionBus().asyncCall(call);
	_ids.erase(i);
}

QString Notifications::imagePath(const QString &peerId) const {
	const auto ratio = style::DevicePixelRatio();
	auto image = QImage(
		QSize(kImageSize, kImageSize) * ratio,
		QImage::Format_ARGB32_Premultiplied);
	image.setDevicePixelRatio(ratio);
	image.fill(Qt::transparent);
	{
		auto p = QPainter(&image);
		const auto rect = QRect(0, 0, kImageSize, kImageSize);
		if (_session->isSelf(peerId)) {
			Ui::PaintNotesUserpic(p, rect);
		} else {
			Ui::PaintUserpic(
				p,
				rect,
				_session->userpic(peerId, kImageSize),
				peerId,
				_session->name(peerId));
		}
	}
	const auto name = QCryptographicHash::hash(
		peerId.toUtf8(),
		QCryptographicHash::Sha256).toHex().left(16);
	return SaveImage(image, QString::fromLatin1(name));
}

bool Notifications::takeSoundTurn() {
	const auto now = crl::now();
	if (_lastSound && now - _lastSound < kSoundInterval) {
		return false;
	}
	_lastSound = now;
	return true;
}

void Notifications::playSoundOurselves() {
	for (const auto &[program, arguments] : {
		std::pair{ u"pw-play"_q, QStringList{ _soundPath } },
		std::pair{ u"paplay"_q, QStringList{ _soundPath } },
		std::pair{ u"canberra-gtk-play"_q, QStringList{ u"-f"_q, _soundPath } },
	}) {
		if (QProcess::startDetached(program, arguments)) {
			return;
		}
	}
}

void Notifications::actionInvoked(uint id, const QString &action) {
	const auto i = ranges::find(_ids, id, [](const auto &pair) {
		return pair.second;
	});
	if (i == end(_ids)) {
		return;
	}
	const auto conversationId = i->first;
	if (action == u"default"_q) {
		_activations.fire_copy(conversationId);
	} else if (action == u"mark-read"_q) {
		_session->service()->markRead(conversationId);
	}
}

void Notifications::activationToken(uint id, const QString &token) {
	// Lets Wayland compositors give our window focus for the click.
	qputenv("XDG_ACTIVATION_TOKEN", token.toUtf8());
}

void Notifications::notificationReplied(uint id, const QString &text) {
	const auto i = ranges::find(_ids, id, [](const auto &pair) {
		return pair.second;
	});
	if (i == end(_ids) || text.trimmed().isEmpty()) {
		return;
	}
	const auto conversationId = i->first;
	const auto conversation = _session->conversation(conversationId);
	const auto service = _session->service();
	if (!conversation || !conversation->canWrite() || service->unlinked()) {
		_activations.fire_copy(conversationId);
		return;
	}
	service->sendText(conversationId, { text.trimmed() });
	service->markRead(conversationId);
}

void Notifications::notificationClosed(uint id, uint reason) {
	const auto i = ranges::find(_ids, id, [](const auto &pair) {
		return pair.second;
	});
	if (i != end(_ids)) {
		_ids.erase(i);
	}
}

} // namespace Window
