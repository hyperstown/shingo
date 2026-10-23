// This file is part of Shingo, a native Signal client.
#include "data/data_session.h"

#include "core/core_service.h"
#include "ui/painter.h"

#include <QtGui/QPainterPath>

namespace Data {
namespace {

[[nodiscard]] QImage PrepareCircle(const QImage &original, int size) {
	const auto ratio = style::DevicePixelRatio();
	auto result = QImage(
		QSize(size, size) * ratio,
		QImage::Format_ARGB32_Premultiplied);
	result.setDevicePixelRatio(ratio);
	result.fill(Qt::transparent);

	auto p = QPainter(&result);
	auto hq = PainterHighQualityEnabler(p);
	auto clip = QPainterPath();
	clip.addEllipse(QRectF(0, 0, size, size));
	p.setClipPath(clip);
	const auto side = std::min(original.width(), original.height());
	const auto source = QRect(
		(original.width() - side) / 2,
		(original.height() - side) / 2,
		side,
		side);
	p.drawImage(QRect(0, 0, size, size), original, source);
	return result;
}

} // namespace

Session::Session(not_null<Core::Service*> service)
: _service(service) {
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

	_service->loadConversations();
}

not_null<Core::Service*> Session::service() const {
	return _service;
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

QImage Session::userpic(const QString &id, int size) const {
	const auto conversation = this->conversation(id);
	if (!conversation || conversation->avatar.isEmpty()) {
		return QImage();
	}
	auto &photo = _photos[id];
	if (photo.path != conversation->avatar) {
		photo = Photo{
			.path = conversation->avatar,
			.original = QImage(conversation->avatar),
		};
	}
	if (photo.original.isNull()) {
		return QImage();
	}
	auto &circle = photo.circles[size];
	if (circle.isNull()
		|| circle.devicePixelRatio() != style::DevicePixelRatio()) {
		circle = PrepareCircle(photo.original, size);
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
	_indices.clear();
	auto unread = 0;
	for (auto i = 0, count = int(_conversations.size()); i != count; ++i) {
		const auto &conversation = _conversations[i];
		_indices.emplace(conversation.id, i);
		if (!conversation.muted && !conversation.archived) {
			unread += conversation.unread;
		}
	}
	_unreadCount = unread;
}

} // namespace Data
