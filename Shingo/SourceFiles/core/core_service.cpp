// This file is part of Shingo, a native Signal client.
#include "core/core_service.h"

#include "core/core_api.h"

#include <QtCore/QCborArray>
#include <QtCore/QCborMap>
#include <QtCore/QCborValue>

namespace Core {
namespace {

[[nodiscard]] Data::ConnectionState ParseConnectionState(const QString &state) {
	using State = Data::ConnectionState;
	return (state == u"connecting"_q)
		? State::Connecting
		: (state == u"updating"_q)
		? State::Updating
		: (state == u"online"_q)
		? State::Online
		: (state == u"unlinked"_q)
		? State::Unlinked
		: (state == u"expired"_q)
		? State::Expired
		: State::Offline;
}

[[nodiscard]] CaptchaState ParseCaptchaState(const QString &state) {
	return (state == u"needed"_q)
		? CaptchaState::Needed
		: (state == u"checking"_q)
		? CaptchaState::Checking
		: (state == u"solved"_q)
		? CaptchaState::Solved
		: CaptchaState::Failed;
}

[[nodiscard]] Data::MessageStatus ParseMessageStatus(const QString &status) {
	using Status = Data::MessageStatus;
	return (status == u"sending"_q)
		? Status::Sending
		: (status == u"failed"_q)
		? Status::Failed
		: (status == u"delivered"_q)
		? Status::Delivered
		: (status == u"read"_q)
		? Status::Read
		: Status::Sent;
}

[[nodiscard]] Data::AttachmentKind ParseAttachmentKind(const QString &kind) {
	using Kind = Data::AttachmentKind;
	return (kind == u"image"_q)
		? Kind::Image
		: (kind == u"gif"_q)
		? Kind::Gif
		: (kind == u"sticker"_q)
		? Kind::Sticker
		: (kind == u"video"_q)
		? Kind::Video
		: (kind == u"voice"_q)
		? Kind::Voice
		: (kind == u"audio"_q)
		? Kind::Audio
		: Kind::File;
}

[[nodiscard]] Data::AttachmentState ParseAttachmentState(const QString &state) {
	using State = Data::AttachmentState;
	return (state == u"queued"_q)
		? State::Queued
		: (state == u"downloading"_q)
		? State::Downloading
		: (state == u"ready"_q)
		? State::Ready
		: (state == u"failed"_q)
		? State::Failed
		: (state == u"uploading"_q)
		? State::Uploading
		: State::Pending;
}

[[nodiscard]] Data::Attachment ParseAttachment(const QCborMap &map) {
	return {
		.id = map[u"id"_q].toInteger(),
		.kind = ParseAttachmentKind(map[u"kind"_q].toString()),
		.contentType = map[u"content_type"_q].toString(),
		.fileName = map[u"file_name"_q].toString(),
		.size = map[u"size"_q].toInteger(),
		.dimensions = QSize(
			int(map[u"width"_q].toInteger()),
			int(map[u"height"_q].toInteger())),
		.blurHash = map[u"blur_hash"_q].toString(),
		.path = map[u"path"_q].toString(),
		.state = ParseAttachmentState(map[u"state"_q].toString()),
		.waveform = map[u"waveform"_q].toByteArray(),
		.duration = map[u"duration"_q].toDouble(),
		.thumbnail = map[u"thumbnail"_q].toString(),
	};
}

[[nodiscard]] Data::VerifiedState ParseVerified(const QString &state) {
	using State = Data::VerifiedState;
	return (state == u"verified"_q)
		? State::Verified
		: (state == u"unverified"_q)
		? State::Unverified
		: State::Default;
}

[[nodiscard]] Data::Conversation ParseConversation(const QCborMap &map) {
	auto untrusted = std::vector<QString>();
	for (const auto &id : map[u"untrusted"_q].toArray()) {
		untrusted.push_back(id.toString());
	}
	const auto role = map[u"group"_q].toMap();
	return {
		.id = map[u"id"_q].toString(),
		.group = (map[u"kind"_q].toString() == u"group"_q),
		.title = map[u"title"_q].toString(),
		.phone = map[u"phone"_q].toString(),
		.avatar = map[u"avatar"_q].toString(),
		.lastActivity = uint64(map[u"last_activity"_q].toInteger()),
		.unread = int(map[u"unread"_q].toInteger()),
		.unreadReactions = int(map[u"unread_reactions"_q].toInteger()),
		.unreadEdits = int(map[u"unread_edits"_q].toInteger()),
		.preview = map[u"preview"_q].toString(),
		.previewMedia = map[u"preview_media"_q].toString(),
		.previewAuthor = map[u"preview_author"_q].toString(),
		.members = int(map[u"members"_q].toInteger()),
		.left = map[u"left"_q].toBool(),
		.muted = map[u"muted"_q].toBool(),
		.mutedUntil = uint64(map[u"muted_until"_q].toInteger()),
		.notifyCalls = map[u"notify_calls"_q].toBool(),
		.notifyMentions = map[u"notify_mentions"_q].toBool(),
		.notifyReplies = map[u"notify_replies"_q].toBool(),
		.expireTimer = int(map[u"expire_timer"_q].toInteger()),
		.verified = ParseVerified(map[u"verified"_q].toString()),
		.untrusted = std::move(untrusted),
		.heldUp = map[u"held_up"_q].toBool(),
		.archived = map[u"archived"_q].toBool(),
		.pinned = int(map[u"pinned"_q].toInteger()),
		.markedUnread = map[u"marked_unread"_q].toBool(),
		.contact = map[u"contact"_q].toBool(),
		.blocked = map[u"blocked"_q].toBool(),
		.accepted = map[u"accepted"_q].toBool(),
		.ended = role[u"ended"_q].toBool(),
		.admin = role[u"admin"_q].toBool(),
		.lastAdmin = role[u"last_admin"_q].toBool(),
		.invited = role[u"invited"_q].toBool(),
		.requesting = role[u"requesting"_q].toBool(),
		.canEdit = role[u"can_edit"_q].toBool(),
		.canAddMembers = role[u"can_add_members"_q].toBool(),
		.editAdminsOnly = role[u"edit_admins_only"_q].toBool(),
		.addAdminsOnly = role[u"add_admins_only"_q].toBool(),
		.announcementsOnly = role[u"announcements_only"_q].toBool(),
	};
}

[[nodiscard]] QString SerializeMediaKind(Data::MediaKind kind) {
	using Kind = Data::MediaKind;
	switch (kind) {
	case Kind::Photos: return u"photos"_q;
	case Kind::Videos: return u"videos"_q;
	case Kind::Files: return u"files"_q;
	case Kind::Voice: return u"voice"_q;
	}
	Unexpected("Media kind in SerializeMediaKind.");
}

[[nodiscard]] Data::MediaKind ParseMediaKind(const QString &kind) {
	using Kind = Data::MediaKind;
	return (kind == u"photos"_q)
		? Kind::Photos
		: (kind == u"videos"_q)
		? Kind::Videos
		: (kind == u"voice"_q)
		? Kind::Voice
		: Kind::Files;
}

[[nodiscard]] Data::ConversationInfo ParseInfo(const QCborMap &map) {
	auto members = std::vector<Data::GroupMember>();
	for (const auto &item : map[u"members"_q].toArray()) {
		const auto member = item.toMap();
		members.push_back({
			.id = member[u"id"_q].toString(),
			.admin = member[u"admin"_q].toBool(),
		});
	}
	auto invited = std::vector<Data::GroupInvited>();
	for (const auto &item : map[u"invited"_q].toArray()) {
		const auto person = item.toMap();
		invited.push_back({
			.id = person[u"id"_q].toString(),
			.addedBy = person[u"added_by"_q].toString(),
		});
	}
	auto requests = std::vector<QString>();
	for (const auto &item : map[u"requests"_q].toArray()) {
		requests.push_back(item.toString());
	}
	auto commonGroups = std::vector<QString>();
	for (const auto &item : map[u"common_groups"_q].toArray()) {
		commonGroups.push_back(item.toString());
	}
	return {
		.conversationId = map[u"conversation_id"_q].toString(),
		.about = map[u"about"_q].toString(),
		.nicknameGiven = map[u"nickname_given"_q].toString(),
		.nicknameFamily = map[u"nickname_family"_q].toString(),
		.note = map[u"note"_q].toString(),
		.description = map[u"description"_q].toString(),
		.members = std::move(members),
		.invited = std::move(invited),
		.requests = std::move(requests),
		.link = map[u"link"_q].toString(),
		.linkApproval = map[u"link_approval"_q].toBool(),
		.commonGroups = std::move(commonGroups),
		.photos = int(map[u"photos"_q].toInteger()),
		.videos = int(map[u"videos"_q].toInteger()),
		.files = int(map[u"files"_q].toInteger()),
		.voice = int(map[u"voice"_q].toInteger()),
	};
}

[[nodiscard]] std::optional<Data::Quote> ParseQuote(const QCborValue &value) {
	if (!value.isMap()) {
		return std::nullopt;
	}
	const auto map = value.toMap();
	return Data::Quote{
		.messageId = map[u"message_id"_q].toInteger(),
		.author = map[u"author"_q].toString(),
		.text = map[u"text"_q].toString(),
		.media = map[u"media"_q].toString(),
		.thumbnail = map[u"thumbnail"_q].toString(),
	};
}

constexpr auto kTextStyles = std::array{
	Data::TextStyle::Bold,
	Data::TextStyle::Italic,
	Data::TextStyle::Spoiler,
	Data::TextStyle::Strikethrough,
	Data::TextStyle::Monospace,
};

[[nodiscard]] QString SerializeStyle(Data::TextStyle style) {
	using Style = Data::TextStyle;
	switch (style) {
	case Style::Bold: return u"bold"_q;
	case Style::Italic: return u"italic"_q;
	case Style::Spoiler: return u"spoiler"_q;
	case Style::Strikethrough: return u"strikethrough"_q;
	case Style::Monospace: return u"monospace"_q;
	}
	Unexpected("Style in SerializeStyle.");
}

[[nodiscard]] std::vector<Data::BodyRange> ParseRanges(const QCborArray &list) {
	auto result = std::vector<Data::BodyRange>();
	for (const auto &item : list) {
		const auto map = item.toMap();
		const auto style = map[u"style"_q].toString();
		const auto i = ranges::find(kTextStyles, style, SerializeStyle);
		result.push_back({
			.start = int(map[u"start"_q].toInteger()),
			.length = int(map[u"length"_q].toInteger()),
			.mention = map[u"mention"_q].toString(),
			.style = (i != end(kTextStyles))
				? std::make_optional(*i)
				: std::nullopt,
		});
	}
	return result;
}

[[nodiscard]] QCborArray SerializeRanges(
		const std::vector<Data::BodyRange> &list) {
	auto result = QCborArray();
	for (const auto &range : list) {
		auto map = QCborMap{
			{ u"start"_q, range.start },
			{ u"length"_q, range.length },
		};
		if (!range.mention.isEmpty()) {
			map.insert(u"mention"_q, range.mention);
		} else if (range.style) {
			map.insert(u"style"_q, SerializeStyle(*range.style));
		}
		result.append(map);
	}
	return result;
}

[[nodiscard]] std::vector<Data::Reaction> ParseReactions(
		const QCborArray &list) {
	auto result = std::vector<Data::Reaction>();
	for (const auto &item : list) {
		const auto map = item.toMap();
		auto reactors = std::vector<QString>();
		for (const auto &reactor : map[u"reactors"_q].toArray()) {
			reactors.push_back(reactor.toString());
		}
		result.push_back({
			.emoji = map[u"emoji"_q].toString(),
			.reactors = std::move(reactors),
			.chosen = map[u"chosen"_q].toBool(),
		});
	}
	return result;
}

[[nodiscard]] std::optional<Data::CallItem> ParseCall(const QCborValue &value) {
	if (!value.isMap()) {
		return std::nullopt;
	}
	using Status = Data::CallItem::Status;
	const auto map = value.toMap();
	const auto mode = map[u"mode"_q].toString();
	const auto status = map[u"status"_q].toString();
	return Data::CallItem{
		.callId = map[u"call_id"_q].toInteger(),
		.group = (mode != u"direct"_q),
		.adhoc = (mode == u"adhoc"_q),
		.video = (map[u"kind"_q].toString() == u"video"_q),
		.incoming = (map[u"direction"_q].toString() == u"incoming"_q),
		.status = (status == u"missed"_q)
			? Status::Missed
			: (status == u"declined"_q)
			? Status::Declined
			: (status == u"pending"_q
				|| status == u"generic_group_call"_q
				|| status == u"outgoing_ring"_q
				|| status == u"ringing"_q
				|| status == u"generic_adhoc_call"_q)
			? Status::Pending
			: Status::Accepted,
		.duration = map[u"duration"_q].toInteger(),
	};
}

[[nodiscard]] auto ParseLinkPreview(const QCborValue &value)
-> std::optional<Data::LinkPreview> {
	if (!value.isMap()) {
		return std::nullopt;
	}
	const auto map = value.toMap();
	const auto image = map[u"image"_q];
	return Data::LinkPreview{
		.url = map[u"url"_q].toString(),
		.domain = map[u"domain"_q].toString(),
		.title = map[u"title"_q].toString(),
		.description = map[u"description"_q].toString(),
		.date = uint64(map[u"date"_q].toInteger()),
		.image = (image.isMap()
			? std::make_optional(ParseAttachment(image.toMap()))
			: std::nullopt),
	};
}

[[nodiscard]] QCborValue SerializePreview(
		const std::optional<Data::OutgoingLinkPreview> &preview) {
	if (!preview) {
		return QCborValue(nullptr);
	}
	auto map = QCborMap{
		{ u"url"_q, preview->url },
		{ u"title"_q, preview->title },
		{ u"description"_q, preview->description },
		{ u"existing"_q, preview->existing },
	};
	if (preview->date) {
		map.insert(u"date"_q, qint64(preview->date));
	}
	if (const auto &image = preview->image) {
		map.insert(u"image"_q, QCborMap{
			{ u"path"_q, image->path },
			{ u"content_type"_q, image->contentType },
			{ u"width"_q, std::max(image->dimensions.width(), 0) },
			{ u"height"_q, std::max(image->dimensions.height(), 0) },
		});
	}
	return map;
}

[[nodiscard]] std::optional<Data::Poll> ParsePoll(const QCborValue &value) {
	if (!value.isMap()) {
		return std::nullopt;
	}
	const auto map = value.toMap();
	auto result = Data::Poll{
		.question = map[u"question"_q].toString(),
		.allowMultiple = map[u"allow_multiple"_q].toBool(),
		.ended = map[u"ended"_q].toBool(),
	};
	for (const auto &option : map[u"options"_q].toArray()) {
		result.options.push_back(option.toString());
	}
	for (const auto &item : map[u"votes"_q].toArray()) {
		const auto vote = item.toMap();
		auto options = std::vector<int>();
		for (const auto &index : vote[u"options"_q].toArray()) {
			options.push_back(int(index.toInteger()));
		}
		result.votes.push_back({
			.voter = vote[u"voter"_q].toString(),
			.options = std::move(options),
		});
	}
	return result;
}

[[nodiscard]] std::vector<Data::ContactEntry> ParseContactEntries(
		const QCborValue &value) {
	auto result = std::vector<Data::ContactEntry>();
	for (const auto &item : value.toArray()) {
		const auto entry = item.toMap();
		result.push_back({
			.value = entry[u"value"_q].toString(),
			.label = entry[u"label"_q].toString(),
		});
	}
	return result;
}

[[nodiscard]] std::optional<Data::SharedContact> ParseSharedContact(
		const QCborValue &value) {
	if (!value.isMap()) {
		return std::nullopt;
	}
	const auto map = value.toMap();
	const auto avatar = map[u"avatar"_q];
	return Data::SharedContact{
		.name = map[u"name"_q].toString(),
		.organization = map[u"organization"_q].toString(),
		.numbers = ParseContactEntries(map[u"numbers"_q]),
		.emails = ParseContactEntries(map[u"emails"_q]),
		.addresses = ParseContactEntries(map[u"addresses"_q]),
		.avatar = (avatar.isMap()
			? std::make_optional(ParseAttachment(avatar.toMap()))
			: std::nullopt),
		.chat = map[u"chat"_q].toString(),
	};
}

void AddQuote(QCborMap &map, const Data::OutgoingQuote &quote) {
	if (quote.id) {
		map.insert(u"quote"_q, quote.id);
	}
	if (!quote.thumbnail.isEmpty()) {
		map.insert(u"quote_thumbnail"_q, quote.thumbnail);
	}
}

[[nodiscard]] Data::Message ParseMessage(const QCborMap &map) {
	auto attachments = std::vector<Data::Attachment>();
	for (const auto &attachment : map[u"attachments"_q].toArray()) {
		attachments.push_back(ParseAttachment(attachment.toMap()));
	}
	return {
		.id = map[u"id"_q].toInteger(),
		.conversationId = map[u"conversation_id"_q].toString(),
		.author = map[u"author"_q].toString(),
		.outgoing = map[u"outgoing"_q].toBool(),
		.sentAt = uint64(map[u"sent_at"_q].toInteger()),
		.body = map[u"body"_q].toString(),
		.status = ParseMessageStatus(map[u"status"_q].toString()),
		.sendAgain = map[u"send_again"_q].toBool(),
		.service = map[u"service"_q].toBool(),
		.alert = map[u"alert"_q].toBool(),
		.unread = map[u"unread"_q].toBool(),
		.edited = map[u"edited"_q].toBool(),
		.editedAt = uint64(map[u"edited_at"_q].toInteger()),
		.deleted = map[u"deleted"_q].toBool(),
		.attachments = std::move(attachments),
		.quote = ParseQuote(map[u"quote"_q]),
		.reactions = ParseReactions(map[u"reactions"_q].toArray()),
		.expireTimer = int(map[u"expire_timer"_q].toInteger()),
		.expiresAt = uint64(map[u"expires_at"_q].toInteger()),
		.bodyRanges = ParseRanges(map[u"body_ranges"_q].toArray()),
		.call = ParseCall(map[u"call"_q]),
		.linkPreview = ParseLinkPreview(map[u"link_preview"_q]),
		.unsupported = map[u"unsupported"_q].toBool(),
		.viewed = map[u"viewed"_q].toBool(),
		.poll = ParsePoll(map[u"poll"_q]),
		.contact = ParseSharedContact(map[u"contact"_q]),
		.viewOnce = map[u"view_once"_q].toBool(),
		.deletedBy = map[u"deleted_by"_q].toString(),
		.noticeTarget = map[u"notice_target"_q].toInteger(),
	};
}

[[nodiscard]] std::vector<Data::Message> ParseMessages(const QCborArray &list) {
	auto result = std::vector<Data::Message>();
	result.reserve(list.size());
	for (const auto &message : list) {
		result.push_back(ParseMessage(message.toMap()));
	}
	return result;
}

// "newest", or { "before": id }.
[[nodiscard]] QCborValue SerializePage(Data::MessagesPage page) {
	using Type = Data::MessagesPage::Type;
	switch (page.type) {
	case Type::Opening: return u"opening"_q;
	case Type::Newest: return u"newest"_q;
	case Type::Before: return QCborMap{ { u"before"_q, page.id } };
	case Type::After: return QCborMap{ { u"after"_q, page.id } };
	case Type::Around: return QCborMap{ { u"around"_q, page.id } };
	}
	Unexpected("Type in SerializePage.");
}

[[nodiscard]] Data::MessagesPage ParsePage(const QCborValue &value) {
	using Type = Data::MessagesPage::Type;
	if (!value.isMap()) {
		return {
			.type = (value.toString() == u"newest"_q)
				? Type::Newest
				: Type::Opening,
		};
	}
	const auto map = value.toMap();
	for (const auto &[key, type] : {
		std::pair{ u"before"_q, Type::Before },
		std::pair{ u"after"_q, Type::After },
		std::pair{ u"around"_q, Type::Around },
	}) {
		if (const auto id = map[key]; id.isInteger()) {
			return { .type = type, .id = id.toInteger() };
		}
	}
	return {};
}

[[nodiscard]] AccountInfo ParseAccount(const QCborMap &map) {
	return {
		.aci = map[u"aci"_q].toString(),
		.number = map[u"number"_q].toString(),
		.deviceId = int(map[u"device_id"_q].toInteger()),
		.deviceName = map[u"device_name"_q].toString(),
	};
}

} // namespace

Service::Service(const QString &dataPath) {
	const auto path = dataPath.toUtf8();
	_core = shingo_core_new(
		reinterpret_cast<const uint8_t*>(path.constData()),
		path.size(),
		&Service::Wake,
		this);
	if (!_core) {
		const auto error = shingo_core_start_error();
		_startError = QString::fromUtf8(
			reinterpret_cast<const char*>(error.data),
			error.len);
		shingo_buffer_free(error);
	}
}

Service::~Service() {
	// Joins the core threads, so Wake() is never called after this.
	shingo_core_free(base::take(_core));
}

bool Service::valid() const {
	return _core != nullptr;
}

QString Service::startError() const {
	return _startError;
}

void Service::Wake(void *context) {
	const auto service = static_cast<Service*>(context);
	crl::on_main(service, [=] {
		service->processEvents();
	});
}

void Service::processEvents() {
	if (!_core) {
		return;
	}
	const auto buffer = shingo_core_take_events(_core);
	const auto events = QCborValue::fromCbor(QByteArray::fromRawData(
		reinterpret_cast<const char*>(buffer.data),
		qsizetype(buffer.len))).toArray();
	const auto was = std::exchange(_handlingEvents, true);
	for (const auto &event : events) {
		handleEvent(event.toMap());
	}
	_handlingEvents = was;
	shingo_buffer_free(buffer);
	if (!_handlingEvents) {
		_eventsHandled.fire({});
	}
}

void Service::handleEvent(const QCborMap &event) {
	const auto type = event[u"type"_q].toString();
	if (type == u"needs_linking"_q) {
		_transferProgress = TransferProgress();
		_state = State::NeedsLinking;
	} else if (type == u"link_url"_q) {
		_linkUrls.fire(event[u"url"_q].toString());
	} else if (type == u"link_failed"_q) {
		_linkFailures.fire({
			.expired = event[u"expired"_q].toBool(),
			.otherAccount = event[u"other_account"_q].toBool(),
			.reason = event[u"reason"_q].toString(),
		});
	} else if (type == u"transfer_progress"_q) {
		const auto step = event[u"step"_q].toString();
		_transferProgress = TransferProgress{
			.step = (step == u"downloading"_q)
				? TransferProgress::Step::Downloading
				: (step == u"processing"_q)
				? TransferProgress::Step::Processing
				: TransferProgress::Step::Waiting,
			.current = event[u"current"_q].toInteger(),
			.total = event[u"total"_q].toInteger(),
		};
		_state = State::Transferring;
	} else if (type == u"transfer_failed"_q) {
		_state = State::Transferring;
		_transferFailures.fire({
			.retriable = event[u"retriable"_q].toBool(),
			.reason = event[u"reason"_q].toString(),
		});
	} else if (type == u"linked"_q) {
		_account = ParseAccount(event[u"account"_q].toMap());
		_state = State::Linked;
	} else if (type == u"account_changed"_q) {
		_account = ParseAccount(event[u"account"_q].toMap());
		_accountChanges.fire({});
	} else if (type == u"link_preview"_q) {
		const auto preview = event[u"preview"_q];
		const auto map = preview.toMap();
		_linkPreviewFetched.fire({
			.url = event[u"url"_q].toString(),
			.found = preview.isMap(),
			.title = map[u"title"_q].toString(),
			.description = map[u"description"_q].toString(),
			.date = uint64(map[u"date"_q].toInteger()),
			.image = map[u"image"_q].toString(),
			.imageType = map[u"image_content_type"_q].toString(),
		});
	} else if (type == u"self_profile"_q) {
		_selfProfile = SelfProfile{
			.name = event[u"name"_q].toString(),
			.givenName = event[u"given_name"_q].toString(),
			.familyName = event[u"family_name"_q].toString(),
			.about = event[u"about"_q].toString(),
			.aboutEmoji = event[u"about_emoji"_q].toString(),
			.username = event[u"username"_q].toString(),
			.number = event[u"number"_q].toString(),
			.avatar = QImage::fromData(event[u"avatar"_q].toByteArray()),
		};
		_selfProfileChanges.fire({});
	} else if (type == u"preferred_reactions"_q) {
		_preferredReactions.clear();
		for (const auto &emoji : event[u"emoji"_q].toArray()) {
			_preferredReactions.push_back(emoji.toString());
		}
	} else if (type == u"phone_settings"_q) {
		_phoneSettings = PhoneSettings{
			.linkPreviews = event[u"link_previews"_q].toBool(),
			.defaultTimer = int(event[u"default_timer"_q].toInteger()),
		};
	} else if (type == u"connection_state"_q) {
		_connectionState = ParseConnectionState(event[u"state"_q].toString());
		if (_connectionState.current() != Data::ConnectionState::Updating) {
			_catchingUp = 0;
		}
	} else if (type == u"catching_up"_q) {
		_catchingUp = int(event[u"messages"_q].toInteger());
	} else if (type == u"conversations"_q) {
		auto list = std::vector<Data::Conversation>();
		for (const auto &item : event[u"conversations"_q].toArray()) {
			list.push_back(ParseConversation(item.toMap()));
		}
		_conversationsLoaded.fire(std::move(list));
	} else if (type == u"conversation_updated"_q) {
		_conversationUpdates.fire(
			ParseConversation(event[u"conversation"_q].toMap()));
	} else if (type == u"messages"_q) {
		_messagesLoaded.fire({
			.conversationId = event[u"conversation_id"_q].toString(),
			.page = ParsePage(event[u"page"_q]),
			.messages = ParseMessages(event[u"messages"_q].toArray()),
			.older = event[u"older"_q].toBool(),
			.newer = event[u"newer"_q].toBool(),
			.unread = event[u"unread"_q].toInteger(),
		});
	} else if (type == u"message_added"_q) {
		_messageAdded.fire(ParseMessage(event[u"message"_q].toMap()));
	} else if (type == u"reacted"_q) {
		_reacted.fire({
			.conversationId = event[u"conversation_id"_q].toString(),
			.reactor = event[u"reactor"_q].toString(),
			.emoji = event[u"emoji"_q].toString(),
			.message = ParseMessage(event[u"message"_q].toMap()),
		});
	} else if (type == u"message_updated"_q) {
		_messageUpdated.fire(ParseMessage(event[u"message"_q].toMap()));
	} else if (type == u"message_removed"_q) {
		_messageRemoved.fire({
			.conversationId = event[u"conversation_id"_q].toString(),
			.messageId = event[u"message_id"_q].toInteger(),
		});
	} else if (type == u"receipts"_q) {
		auto receipts = std::vector<Data::Receipt>();
		for (const auto &item : event[u"receipts"_q].toArray()) {
			const auto map = item.toMap();
			receipts.push_back({
				.recipient = map[u"recipient"_q].toString(),
				.deliveredAt = uint64(map[u"delivered_at"_q].toInteger()),
				.readAt = uint64(map[u"read_at"_q].toInteger()),
			});
		}
		_receiptsLoaded.fire({
			.messageId = event[u"message_id"_q].toInteger(),
			.receipts = std::move(receipts),
		});
	} else if (type == u"info"_q) {
		_infoLoaded.fire(ParseInfo(event[u"info"_q].toMap()));
	} else if (type == u"media"_q) {
		auto items = std::vector<Data::MediaItem>();
		for (const auto &item : event[u"items"_q].toArray()) {
			const auto map = item.toMap();
			items.push_back({
				.messageId = map[u"message_id"_q].toInteger(),
				.sentAt = uint64(map[u"sent_at"_q].toInteger()),
				.attachment = ParseAttachment(map[u"attachment"_q].toMap()),
			});
		}
		_mediaLoaded.fire({
			.conversationId = event[u"conversation_id"_q].toString(),
			.kind = ParseMediaKind(event[u"kind"_q].toString()),
			.items = std::move(items),
		});
	} else if (type == u"export_progress"_q) {
		const auto step = event[u"step"_q].toString();
		_exportProgress.fire({
			.conversationId = event[u"conversation_id"_q].toString(),
			.step = ((step == u"writing"_q)
				? Data::ExportStep::Writing
				: (step == u"copying"_q)
				? Data::ExportStep::Copying
				: Data::ExportStep::Downloading),
			.done = int(event[u"done"_q].toInteger()),
			.total = int(event[u"total"_q].toInteger()),
		});
	} else if (type == u"export_finished"_q) {
		_exportResults.fire({
			.conversationId = event[u"conversation_id"_q].toString(),
			.path = event[u"path"_q].toString(),
			.folder = event[u"folder"_q].toString(),
			.files = int(event[u"files"_q].toInteger()),
			.size = event[u"size"_q].toInteger(),
		});
	} else if (type == u"export_failed"_q) {
		_exportResults.fire({
			.conversationId = event[u"conversation_id"_q].toString(),
			.error = event[u"reason"_q].toString(),
		});
	} else if (type == u"group_created"_q) {
		_groupCreated.fire(event[u"conversation_id"_q].toString());
	} else if (type == u"edit_history"_q) {
		auto history = Data::EditHistory{
			.messageId = event[u"message_id"_q].toInteger(),
		};
		for (const auto &item : event[u"revisions"_q].toArray()) {
			const auto revision = item.toMap();
			history.revisions.push_back({
				.sentAt = uint64(revision[u"sent_at"_q].toInteger()),
				.body = revision[u"body"_q].toString(),
				.bodyRanges = ParseRanges(revision[u"body_ranges"_q].toArray()),
			});
		}
		_editHistoryLoaded.fire(std::move(history));
	} else if (type == u"pinned_messages"_q) {
		auto pinned = Data::PinnedMessages{
			.conversationId = event[u"conversation_id"_q].toString(),
		};
		for (const auto &item : event[u"pins"_q].toArray()) {
			const auto pin = item.toMap();
			pinned.pins.push_back({
				.message = ParseMessage(pin[u"message"_q].toMap()),
				.pinnedAt = uint64(pin[u"pinned_at"_q].toInteger()),
				.expiresAt = uint64(pin[u"expires_at"_q].toInteger()),
			});
		}
		_pinnedMessages.fire(std::move(pinned));
	} else if (type == u"group_joined"_q) {
		_groupJoined.fire(event[u"conversation_id"_q].toString());
	} else if (type == u"group_link"_q) {
		const auto group = event[u"group"_q].toMap();
		_groupLinks.fire({
			.url = event[u"url"_q].toString(),
			.conversationId = group[u"conversation_id"_q].toString(),
			.title = group[u"title"_q].toString(),
			.description = group[u"description"_q].toString(),
			.memberCount = int(group[u"member_count"_q].toInteger()),
			.approval = group[u"approval"_q].toBool(),
			.requested = group[u"requested"_q].toBool(),
			.member = group[u"member"_q].toBool(),
			.avatar = group[u"avatar"_q].toString(),
			.error = event[u"error"_q].toString(),
		});
	} else if (type == u"calls"_q) {
		auto calls = std::vector<Data::CallRecord>();
		for (const auto &value : event[u"calls"_q].toArray()) {
			const auto map = value.toMap();
			if (const auto call = ParseCall(map[u"call"_q])) {
				calls.push_back({
					.peerId = map[u"peer_id"_q].toString(),
					.timestamp = uint64(map[u"timestamp"_q].toInteger()),
					.call = *call,
				});
			}
		}
		_callsLoaded.fire(std::move(calls));
	} else if (type == u"call_links"_q) {
		auto links = std::vector<Data::CallLink>();
		for (const auto &value : event[u"links"_q].toArray()) {
			const auto map = value.toMap();
			links.push_back({
				.roomId = map[u"room_id"_q].toString(),
				.rootKey = map[u"root_key"_q].toByteArray(),
				.adminKey = map[u"admin_key"_q].toByteArray(),
				.name = map[u"name"_q].toString(),
				.restrictions = map[u"restrictions"_q].toString(),
				.revoked = map[u"revoked"_q].toBool(),
				.expiration = uint64(map[u"expiration"_q].toInteger()),
			});
		}
		_callLinksLoaded.fire(std::move(links));
	} else if (type == u"call_signal"_q
		|| type == u"call_signal_sent"_q
		|| type == u"ice_servers"_q
		|| type == u"call_opaque"_q
		|| type == u"group_call_auth"_q
		|| type == u"call_link_auth"_q
		|| type == u"group_call_update"_q) {
		_callEvents.fire_copy(event);
	} else if (type == u"conversation_cleared"_q) {
		_conversationCleared.fire(event[u"conversation_id"_q].toString());
	} else if (type == u"typing"_q) {
		_typingUpdates.fire({
			.conversationId = event[u"conversation_id"_q].toString(),
			.sender = event[u"sender"_q].toString(),
			.device = int(event[u"device"_q].toInteger()),
			.started = event[u"started"_q].toBool(),
		});
	} else if (type == u"search_results"_q) {
		auto results = std::vector<Data::SearchResult>();
		for (const auto &item : event[u"results"_q].toArray()) {
			const auto map = item.toMap();
			results.push_back({
				.messageId = map[u"message_id"_q].toInteger(),
				.conversationId = map[u"conversation_id"_q].toString(),
				.author = map[u"author"_q].toString(),
				.outgoing = map[u"outgoing"_q].toBool(),
				.sentAt = uint64(map[u"sent_at"_q].toInteger()),
				.text = map[u"text"_q].toString(),
			});
		}
		_searchResults.fire({
			.query = event[u"query"_q].toString(),
			.conversationId = event[u"conversation_id"_q].toString(),
			.results = std::move(results),
		});
	} else if (type == u"safety_number"_q) {
		const auto number = event[u"number"_q].toMap();
		_safetyNumberLoaded.fire({
			.conversationId = event[u"conversation_id"_q].toString(),
			.digits = number[u"digits"_q].toString(),
			.qr = number[u"qr"_q].toByteArray(),
			.verified = ParseVerified(number[u"verified"_q].toString()),
		});
	} else if (type == u"captcha"_q) {
		_captchaState.force_assign(
			ParseCaptchaState(event[u"state"_q].toString()));
	} else if (type == u"error"_q) {
		_errors.fire(event[u"message"_q].toString());
	} else if (type == u"send_failed"_q) {
		qWarning()
			<< "Send failed:"
			<< event[u"reason"_q].toString();
	} else {
		qWarning() << "Unknown core event:" << type;
	}
}

void Service::send(const QCborMap &command) {
	const auto bytes = command.toCborValue().toCbor();
	shingo_core_send(
		_core,
		reinterpret_cast<const uint8_t*>(bytes.constData()),
		bytes.size());
}

State Service::state() const {
	return _state.current();
}

rpl::producer<State> Service::stateValue() const {
	return _state.value();
}

const AccountInfo &Service::account() const {
	return _account;
}

rpl::producer<> Service::accountChanges() const {
	return _accountChanges.events();
}

const SelfProfile &Service::selfProfile() const {
	return _selfProfile;
}

rpl::producer<> Service::selfProfileChanges() const {
	return _selfProfileChanges.events();
}

const std::vector<QString> &Service::preferredReactions() const {
	return _preferredReactions;
}

PhoneSettings Service::phoneSettings() const {
	return _phoneSettings.current();
}

rpl::producer<PhoneSettings> Service::phoneSettingsValue() const {
	return _phoneSettings.value();
}

void Service::startLinking(const QString &deviceName) {
	send(QCborMap{
		{ u"type"_q, u"start_linking"_q },
		{ u"device_name"_q, deviceName },
		{ u"keep"_q, (state() == State::Relinking) && _relinkKeeps },
	});
}

void Service::cancelLinking() {
	send(QCborMap{ { u"type"_q, u"cancel_linking"_q } });
}

void Service::relink(bool keep) {
	if (unlinked()) {
		_relinkKeeps = keep;
		_state = State::Relinking;
	}
}

void Service::cancelRelinking() {
	if (state() == State::Relinking) {
		_state = State::Linked;
	}
}

rpl::producer<QString> Service::linkUrls() const {
	return _linkUrls.events();
}

rpl::producer<LinkFailure> Service::linkFailures() const {
	return _linkFailures.events();
}

rpl::producer<TransferProgress> Service::transferProgressValue() const {
	return _transferProgress.value();
}

rpl::producer<TransferFailure> Service::transferFailures() const {
	return _transferFailures.events();
}

void Service::retryTransfer() {
	send(QCborMap{ { u"type"_q, u"retry_transfer"_q } });
}

void Service::cancelTransfer() {
	send(QCborMap{ { u"type"_q, u"cancel_transfer"_q } });
}

rpl::producer<Data::ConnectionState> Service::connectionStateValue() const {
	return _connectionState.value();
}

bool Service::unlinked() const {
	return (_connectionState.current() == Data::ConnectionState::Unlinked);
}

rpl::producer<int> Service::catchingUpValue() const {
	return _catchingUp.value();
}

bool Service::handlingEvents() const {
	return _handlingEvents;
}

rpl::producer<> Service::eventsHandled() const {
	return _eventsHandled.events();
}

Fn<void()> Service::afterEvents(
		Fn<void()> callback,
		rpl::lifetime &lifetime) {
	const auto pending = lifetime.make_state<bool>(false);
	eventsHandled(
	) | rpl::filter([=] {
		return *pending;
	}) | rpl::on_next([=] {
		*pending = false;
		callback();
	}, lifetime);
	return [=] {
		if (_handlingEvents) {
			*pending = true;
		} else {
			callback();
		}
	};
}

void Service::loadConversations() {
	send(QCborMap{ { u"type"_q, u"load_conversations"_q } });
}

void Service::loadMessages(
		const QString &conversationId,
		Data::MessagesPage page,
		int limit) {
	send(QCborMap{
		{ u"type"_q, u"load_messages"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"page"_q, SerializePage(page) },
		{ u"limit"_q, limit },
	});
}

void Service::markRead(
		const QString &conversationId,
		std::optional<int64> until) {
	send(QCborMap{
		{ u"type"_q, u"mark_read"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"until"_q, until ? QCborValue(*until) : QCborValue(nullptr) },
	});
}

void Service::sendText(
		const QString &conversationId,
		const Data::FormattedText &text,
		const Data::OutgoingQuote &quote,
		const std::optional<Data::OutgoingLinkPreview> &preview) {
	auto map = QCborMap{
		{ u"type"_q, u"send_text"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"body"_q, text.body },
		{ u"ranges"_q, SerializeRanges(text.ranges) },
		{ u"preview"_q, SerializePreview(preview) },
	};
	AddQuote(map, quote);
	send(map);
}

void Service::fetchLinkPreview(const QString &url) {
	send(QCborMap{
		{ u"type"_q, u"fetch_link_preview"_q },
		{ u"url"_q, url },
	});
}

auto Service::linkPreviewFetched() const
-> rpl::producer<FetchedLinkPreview> {
	return _linkPreviewFetched.events();
}

void Service::sendFiles(
		const QString &conversationId,
		const Data::FormattedText &caption,
		const std::vector<Data::OutgoingFile> &files,
		const Data::OutgoingQuote &quote,
		bool viewOnce) {
	auto list = QCborArray();
	for (const auto &file : files) {
		list.append(QCborMap{
			{ u"path"_q, file.path },
			{ u"content_type"_q, file.contentType },
			{ u"file_name"_q, file.fileName },
			{ u"width"_q, std::max(file.dimensions.width(), 0) },
			{ u"height"_q, std::max(file.dimensions.height(), 0) },
		});
	}
	auto map = QCborMap{
		{ u"type"_q, u"send_files"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"body"_q, caption.body },
		{ u"ranges"_q, SerializeRanges(caption.ranges) },
		{ u"files"_q, list },
		{ u"view_once"_q, viewOnce },
	};
	AddQuote(map, quote);
	send(map);
}

void Service::sendVoice(
		const QString &conversationId,
		const QString &path,
		int sampleRate,
		const Data::OutgoingQuote &quote) {
	auto map = QCborMap{
		{ u"type"_q, u"send_voice"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"path"_q, path },
		{ u"sample_rate"_q, sampleRate },
	};
	AddQuote(map, quote);
	send(map);
}

void Service::forwardMessages(
		const std::vector<int64> &messageIds,
		const std::vector<QString> &conversationIds) {
	auto messages = QCborArray();
	for (const auto id : messageIds) {
		messages.append(id);
	}
	auto conversations = QCborArray();
	for (const auto &id : conversationIds) {
		conversations.append(id);
	}
	send(QCborMap{
		{ u"type"_q, u"forward_messages"_q },
		{ u"message_ids"_q, messages },
		{ u"conversation_ids"_q, conversations },
	});
}

void Service::deleteMessages(
		const std::vector<int64> &messageIds,
		bool forEveryone) {
	auto ids = QCborArray();
	for (const auto id : messageIds) {
		ids.append(id);
	}
	send(QCborMap{
		{ u"type"_q, u"delete_messages"_q },
		{ u"message_ids"_q, ids },
		{ u"for_everyone"_q, forEveryone },
	});
}

void Service::react(int64 messageId, const QString &emoji) {
	send(QCborMap{
		{ u"type"_q, u"react"_q },
		{ u"message_id"_q, messageId },
		{ u"emoji"_q, emoji.isEmpty() ? QCborValue(nullptr) : QCborValue(emoji) },
	});
}

void Service::loadReceipts(int64 messageId) {
	send(QCborMap{
		{ u"type"_q, u"load_receipts"_q },
		{ u"message_id"_q, messageId },
	});
}

void Service::loadInfo(const QString &conversationId) {
	send(QCborMap{
		{ u"type"_q, u"load_info"_q },
		{ u"conversation_id"_q, conversationId },
	});
}

void Service::loadMedia(const QString &conversationId, Data::MediaKind kind) {
	send(QCborMap{
		{ u"type"_q, u"load_media"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"kind"_q, SerializeMediaKind(kind) },
	});
}

void Service::setTimer(const QString &conversationId, int seconds) {
	send(QCborMap{
		{ u"type"_q, u"set_timer"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"seconds"_q, seconds },
	});
}

void Service::sendTyping(const QString &conversationId, bool started) {
	send(QCborMap{
		{ u"type"_q, u"send_typing"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"started"_q, started },
	});
}

void Service::sendPoll(
		const QString &conversationId,
		const QString &question,
		const std::vector<QString> &options,
		bool allowMultiple) {
	auto list = QCborArray();
	for (const auto &option : options) {
		list.append(option);
	}
	send(QCborMap{
		{ u"type"_q, u"send_poll"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"question"_q, question },
		{ u"options"_q, list },
		{ u"allow_multiple"_q, allowMultiple },
	});
}

void Service::votePoll(int64 messageId, const std::vector<int> &options) {
	auto list = QCborArray();
	for (const auto option : options) {
		list.append(option);
	}
	send(QCborMap{
		{ u"type"_q, u"vote_poll"_q },
		{ u"message_id"_q, messageId },
		{ u"options"_q, list },
	});
}

void Service::endPoll(int64 messageId) {
	send(QCborMap{
		{ u"type"_q, u"end_poll"_q },
		{ u"message_id"_q, messageId },
	});
}

void Service::openViewOnce(int64 messageId) {
	send(QCborMap{
		{ u"type"_q, u"open_view_once"_q },
		{ u"message_id"_q, messageId },
	});
}

void Service::messageSharedContact(int64 messageId) {
	send(QCborMap{
		{ u"type"_q, u"message_shared_contact"_q },
		{ u"message_id"_q, messageId },
	});
}

void Service::leaveGroup(
		const QString &conversationId,
		const QString &newAdmin) {
	auto map = QCborMap{
		{ u"type"_q, u"leave_group"_q },
		{ u"conversation_id"_q, conversationId },
	};
	if (!newAdmin.isEmpty()) {
		map.insert(u"new_admin"_q, newAdmin);
	}
	send(map);
}

void Service::addGroupMembers(
		const QString &conversationId,
		const std::vector<QString> &members) {
	auto list = QCborArray();
	for (const auto &member : members) {
		list.append(member);
	}
	send(QCborMap{
		{ u"type"_q, u"add_group_members"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"members"_q, list },
	});
}

void Service::removeGroupMember(
		const QString &conversationId,
		const QString &member) {
	send(QCborMap{
		{ u"type"_q, u"remove_group_member"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"member"_q, member },
	});
}

void Service::setGroupAdmin(
		const QString &conversationId,
		const QString &member,
		bool admin) {
	send(QCborMap{
		{ u"type"_q, u"set_group_admin"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"member"_q, member },
		{ u"admin"_q, admin },
	});
}

void Service::updateGroup(
		const QString &conversationId,
		const Data::GroupEdit &edit) {
	auto map = QCborMap{
		{ u"type"_q, u"update_group"_q },
		{ u"conversation_id"_q, conversationId },
	};
	if (edit.title) {
		map.insert(u"title"_q, *edit.title);
	}
	if (edit.description) {
		map.insert(u"description"_q, *edit.description);
	}
	if (edit.avatar) {
		map.insert(u"avatar"_q, *edit.avatar);
	}
	send(map);
}

void Service::setGroupPermissions(
		const QString &conversationId,
		const Data::GroupPermissions &permissions) {
	auto map = QCborMap{
		{ u"type"_q, u"set_group_permissions"_q },
		{ u"conversation_id"_q, conversationId },
	};
	if (permissions.editAdminsOnly) {
		map.insert(u"edit_admins_only"_q, *permissions.editAdminsOnly);
	}
	if (permissions.addAdminsOnly) {
		map.insert(u"add_admins_only"_q, *permissions.addAdminsOnly);
	}
	if (permissions.sendAdminsOnly) {
		map.insert(u"send_admins_only"_q, *permissions.sendAdminsOnly);
	}
	send(map);
}

void Service::answerJoinRequest(
		const QString &conversationId,
		const QString &member,
		bool approve) {
	send(QCborMap{
		{ u"type"_q, u"answer_join_request"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"member"_q, member },
		{ u"approve"_q, approve },
	});
}

void Service::setGroupLink(
		const QString &conversationId,
		bool enabled,
		bool approval,
		bool reset) {
	send(QCborMap{
		{ u"type"_q, u"set_group_link"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"enabled"_q, enabled },
		{ u"approval"_q, approval },
		{ u"reset"_q, reset },
	});
}

void Service::loadGroupLink(const QString &url) {
	send(QCborMap{
		{ u"type"_q, u"load_group_link"_q },
		{ u"url"_q, url },
	});
}

void Service::joinGroup(const QString &url) {
	send(QCborMap{
		{ u"type"_q, u"join_group"_q },
		{ u"url"_q, url },
	});
}

void Service::setAttachmentMedia(
		int64 attachmentId,
		const Data::AttachmentMedia &media) {
	auto map = QCborMap{
		{ u"type"_q, u"set_attachment_media"_q },
		{ u"attachment_id"_q, attachmentId },
	};
	if (!media.waveform.isEmpty()) {
		map.insert(u"waveform"_q, media.waveform);
	}
	if (media.duration > 0.) {
		map.insert(u"duration"_q, media.duration);
	}
	if (!media.thumbnail.isEmpty()) {
		map.insert(u"thumbnail"_q, media.thumbnail);
	}
	if (!media.dimensions.isEmpty()) {
		map.insert(u"width"_q, media.dimensions.width());
		map.insert(u"height"_q, media.dimensions.height());
	}
	send(map);
}

void Service::loadPinnedMessages(const QString &conversationId) {
	send(QCborMap{
		{ u"type"_q, u"load_pinned_messages"_q },
		{ u"conversation_id"_q, conversationId },
	});
}

void Service::pinMessage(int64 messageId, int durationSeconds) {
	auto map = QCborMap{
		{ u"type"_q, u"pin_message"_q },
		{ u"message_id"_q, messageId },
	};
	if (durationSeconds > 0) {
		map.insert(u"duration"_q, durationSeconds);
	}
	send(map);
}

void Service::unpinMessage(int64 messageId) {
	send(QCborMap{
		{ u"type"_q, u"unpin_message"_q },
		{ u"message_id"_q, messageId },
	});
}

void Service::loadEditHistory(int64 messageId) {
	send(QCborMap{
		{ u"type"_q, u"load_edit_history"_q },
		{ u"message_id"_q, messageId },
	});
}

void Service::markViewed(int64 messageId) {
	send(QCborMap{
		{ u"type"_q, u"mark_viewed"_q },
		{ u"message_id"_q, messageId },
	});
}

void Service::searchMessages(
		const QString &query,
		const QString &conversationId) {
	auto command = QCborMap{
		{ u"type"_q, u"search_messages"_q },
		{ u"query"_q, query },
	};
	if (!conversationId.isEmpty()) {
		command.insert(u"conversation_id"_q, conversationId);
	}
	send(command);
}

void Service::deleteConversation(
		const QString &conversationId,
		bool keepInList) {
	send(QCborMap{
		{ u"type"_q, u"delete_conversation"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"keep_in_list"_q, keepInList },
	});
}

void Service::exportChat(
		const QString &conversationId,
		const QString &directory,
		const Data::ExportOptions &options) {
	send(QCborMap{
		{ u"type"_q, u"export_chat"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"directory"_q, directory },
		{ u"options"_q, QCborMap{
			{ u"photos"_q, options.photos },
			{ u"videos"_q, options.videos },
			{ u"voice_messages"_q, options.voiceMessages },
			{ u"stickers"_q, options.stickers },
			{ u"gifs"_q, options.gifs },
			{ u"files"_q, options.files },
			{ u"size_limit"_q, options.sizeLimit },
			{ u"html"_q, options.html },
			{ u"json"_q, options.json },
		} },
	});
}

void Service::createGroup(
		const QString &title,
		const std::vector<QString> &members,
		const QString &avatar) {
	auto list = QCborArray();
	for (const auto &member : members) {
		list.append(member);
	}
	auto map = QCborMap{
		{ u"type"_q, u"create_group"_q },
		{ u"title"_q, title },
		{ u"members"_q, list },
	};
	if (!avatar.isEmpty()) {
		map.insert(u"avatar"_q, avatar);
	}
	send(map);
}

void Service::setProfile(
		const QString &givenName,
		const QString &familyName,
		const QString &about) {
	send(QCborMap{
		{ u"type"_q, u"set_profile"_q },
		{ u"given_name"_q, givenName },
		{ u"family_name"_q, familyName },
		{ u"about"_q, about },
	});
}

void Service::setAvatar(const QString &path) {
	send(QCborMap{
		{ u"type"_q, u"set_avatar"_q },
		{ u"path"_q, path.isEmpty()
			? QCborValue(QCborValue::Null)
			: QCborValue(path) },
	});
}

void Service::sendCallSignal(const QCborMap &signal) {
	send(QCborMap{
		{ u"type"_q, u"send_call_signal"_q },
		{ u"peer"_q, signal[u"peer"_q] },
		{ u"call_id"_q, signal[u"call_id"_q] },
		{ u"device"_q, signal[u"device"_q] },
		{ u"signal"_q, signal[u"signal"_q] },
	});
}

void Service::requestIceServers(int64 callId) {
	send(QCborMap{
		{ u"type"_q, u"get_ice_servers"_q },
		{ u"call_id"_q, callId },
	});
}

void Service::shareProfileForCall(const QString &conversationId) {
	send(QCborMap{
		{ u"type"_q, u"share_profile_for_call"_q },
		{ u"conversation_id"_q, conversationId },
	});
}

void Service::loadCalls() {
	send(QCborMap{ { u"type"_q, u"load_calls"_q } });
}

void Service::clearCallHistory() {
	send(QCborMap{ { u"type"_q, u"clear_call_history"_q } });
}

void Service::recordCall(
		const QString &peerId,
		int64 callId,
		bool video,
		bool incoming,
		const QString &event,
		crl::time duration) {
	send(QCborMap{
		{ u"type"_q, u"record_call"_q },
		{ u"peer_id"_q, peerId },
		{ u"call_id"_q, callId },
		{ u"mode"_q, u"direct"_q },
		{ u"kind"_q, video ? u"video"_q : u"audio"_q },
		{ u"direction"_q, incoming ? u"incoming"_q : u"outgoing"_q },
		{ u"event"_q, event },
		{ u"duration"_q, duration
			? QCborValue(qint64(duration))
			: QCborValue(QCborValue::Null) },
	});
}

void Service::recordGroupCall(
		const QString &conversationId,
		int64 callId,
		const QString &ringerId,
		const QString &event) {
	send(QCborMap{
		{ u"type"_q, u"record_call"_q },
		{ u"peer_id"_q, conversationId },
		{ u"call_id"_q, callId },
		{ u"mode"_q, u"group"_q },
		{ u"kind"_q, u"group"_q },
		{ u"direction"_q, (ringerId == _account.aci)
			? u"outgoing"_q
			: u"incoming"_q },
		{ u"event"_q, event },
		{ u"duration"_q, QCborValue(QCborValue::Null) },
		{ u"ringer"_q, ringerId },
	});
}

void Service::recordCallLinkCall(
		const QString &roomId,
		int64 callId,
		const QString &event) {
	send(QCborMap{
		{ u"type"_q, u"record_call"_q },
		{ u"peer_id"_q, roomId },
		{ u"call_id"_q, callId },
		{ u"mode"_q, u"adhoc"_q },
		{ u"kind"_q, u"adhoc"_q },
		{ u"direction"_q, u"incoming"_q },
		{ u"event"_q, event },
		{ u"duration"_q, QCborValue(QCborValue::Null) },
	});
}

void Service::sendCallOpaque(const QCborMap &message) {
	const auto recipient = message[u"recipient"_q];
	send(QCborMap{
		{ u"type"_q, u"send_call_opaque"_q },
		{ u"recipients"_q, recipient.isByteArray()
			? QCborArray{ recipient }
			: message[u"recipients"_q] },
		{ u"group_id"_q, message.contains(u"group_id"_q)
			? message[u"group_id"_q]
			: QCborValue(QCborValue::Null) },
		{ u"data"_q, message[u"message"_q] },
		{ u"urgent"_q, message[u"urgent"_q] },
	});
}

void Service::requestGroupCallAuth(
		const QString &conversationId,
		bool proof) {
	send(QCborMap{
		{ u"type"_q, u"get_group_call_auth"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"proof"_q, proof },
	});
}

void Service::requestCallLinkAuth(
		const QString &roomId,
		const QByteArray &rootKey,
		bool create) {
	send(QCborMap{
		{ u"type"_q, u"get_call_link_auth"_q },
		{ u"room_id"_q, roomId },
		{ u"root_key"_q, rootKey },
		{ u"create"_q, create },
	});
}

void Service::saveCallLink(const Data::CallLink &link, bool sync) {
	send(QCborMap{
		{ u"type"_q, u"save_call_link"_q },
		{ u"link"_q, QCborMap{
			{ u"room_id"_q, link.roomId },
			{ u"root_key"_q, link.rootKey },
			{ u"admin_key"_q, link.adminKey.isEmpty()
				? QCborValue(QCborValue::Null)
				: QCborValue(link.adminKey) },
			{ u"name"_q, link.name },
			{ u"restrictions"_q, link.restrictions },
			{ u"revoked"_q, link.revoked },
			{ u"expiration"_q, link.expiration
				? QCborValue(qint64(link.expiration))
				: QCborValue(QCborValue::Null) },
		} },
		{ u"sync"_q, sync },
	});
}

void Service::deleteCallLink(const QString &roomId) {
	send(QCborMap{
		{ u"type"_q, u"delete_call_link"_q },
		{ u"room_id"_q, roomId },
	});
}

void Service::loadCallLinks() {
	send(QCborMap{ { u"type"_q, u"load_call_links"_q } });
}

void Service::sendGroupCallUpdate(
		const QString &conversationId,
		const QString &eraId) {
	send(QCborMap{
		{ u"type"_q, u"send_group_call_update"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"era_id"_q, eraId.isEmpty()
			? QCborValue(QCborValue::Null)
			: QCborValue(eraId) },
	});
}

void Service::cancelExport() {
	send(QCborMap{ { u"type"_q, u"cancel_export"_q } });
}

void Service::loadSafetyNumber(const QString &conversationId) {
	send(QCborMap{
		{ u"type"_q, u"load_safety_number"_q },
		{ u"conversation_id"_q, conversationId },
	});
}

void Service::setVerified(const QString &conversationId, bool verified) {
	send(QCborMap{
		{ u"type"_q, u"set_verified"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"verified"_q, verified },
	});
}

void Service::approveSafetyNumbers(const QString &conversationId) {
	send(QCborMap{
		{ u"type"_q, u"approve_safety_numbers"_q },
		{ u"conversation_id"_q, conversationId },
	});
}

void Service::declineSafetyNumbers(const QString &conversationId) {
	send(QCborMap{
		{ u"type"_q, u"decline_safety_numbers"_q },
		{ u"conversation_id"_q, conversationId },
	});
}

void Service::sendAgain(int64 messageId) {
	send(QCborMap{
		{ u"type"_q, u"send_again"_q },
		{ u"message_id"_q, messageId },
	});
}

rpl::producer<CaptchaState> Service::captchaStateValue() const {
	return _captchaState.value();
}

void Service::answerCaptcha(const QString &captcha) {
	send(QCborMap{
		{ u"type"_q, u"answer_captcha"_q },
		{ u"captcha"_q, captcha },
	});
}

void Service::setMutedUntil(const QString &conversationId, uint64 until) {
	send(QCborMap{
		{ u"type"_q, u"set_muted"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"until"_q, qint64(until) },
	});
}

void Service::setArchived(const QString &conversationId, bool archived) {
	send(QCborMap{
		{ u"type"_q, u"set_archived"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"archived"_q, archived },
	});
}

void Service::setPinned(const QString &conversationId, bool pinned) {
	send(QCborMap{
		{ u"type"_q, u"set_pinned"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"pinned"_q, pinned },
	});
}

void Service::answerMessageRequest(
		const QString &conversationId,
		MessageRequestAnswer answer) {
	send(QCborMap{
		{ u"type"_q, u"answer_message_request"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"answer"_q, [&] {
			switch (answer) {
			case MessageRequestAnswer::Accept: return u"accept"_q;
			case MessageRequestAnswer::Block: return u"block"_q;
			case MessageRequestAnswer::Delete: return u"delete"_q;
			}
			Unexpected("Message request answer.");
		}() },
	});
}

void Service::setBlocked(const QString &conversationId, bool blocked) {
	send(QCborMap{
		{ u"type"_q, u"set_blocked"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"blocked"_q, blocked },
	});
}

void Service::setNickname(
		const QString &conversationId,
		const QString &given,
		const QString &family,
		const QString &note) {
	send(QCborMap{
		{ u"type"_q, u"set_nickname"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"given"_q, given },
		{ u"family"_q, family },
		{ u"note"_q, note },
	});
}

void Service::reportSpam(const QString &conversationId, bool block) {
	send(QCborMap{
		{ u"type"_q, u"report_spam"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"block"_q, block },
	});
}

void Service::setMarkedUnread(const QString &conversationId, bool unread) {
	send(QCborMap{
		{ u"type"_q, u"set_marked_unread"_q },
		{ u"conversation_id"_q, conversationId },
		{ u"marked_unread"_q, unread },
	});
}

void Service::editMessage(
		int64 messageId,
		const Data::FormattedText &text,
		const std::optional<Data::OutgoingLinkPreview> &preview) {
	send(QCborMap{
		{ u"type"_q, u"edit_message"_q },
		{ u"message_id"_q, messageId },
		{ u"body"_q, text.body },
		{ u"ranges"_q, SerializeRanges(text.ranges) },
		{ u"preview"_q, SerializePreview(preview) },
	});
}

void Service::downloadAttachment(int64 attachmentId) {
	send(QCborMap{
		{ u"type"_q, u"download_attachment"_q },
		{ u"attachment_id"_q, attachmentId },
	});
}

auto Service::conversationsLoaded() const
-> rpl::producer<std::vector<Data::Conversation>> {
	return _conversationsLoaded.events();
}

rpl::producer<Data::Conversation> Service::conversationUpdates() const {
	return _conversationUpdates.events();
}

rpl::producer<Data::MessagesSlice> Service::messagesLoaded() const {
	return _messagesLoaded.events();
}

rpl::producer<Data::Message> Service::messageAdded() const {
	return _messageAdded.events();
}

rpl::producer<Data::Reacted> Service::reacted() const {
	return _reacted.events();
}

rpl::producer<Data::Message> Service::messageUpdated() const {
	return _messageUpdated.events();
}

rpl::producer<Data::MessageRemoved> Service::messageRemoved() const {
	return _messageRemoved.events();
}

rpl::producer<Data::MessageReceipts> Service::receiptsLoaded() const {
	return _receiptsLoaded.events();
}

rpl::producer<Data::ConversationInfo> Service::infoLoaded() const {
	return _infoLoaded.events();
}

rpl::producer<Data::SharedMedia> Service::mediaLoaded() const {
	return _mediaLoaded.events();
}

rpl::producer<Data::SafetyNumber> Service::safetyNumberLoaded() const {
	return _safetyNumberLoaded.events();
}

auto Service::exportProgress() const -> rpl::producer<Data::ExportProgress> {
	return _exportProgress.events();
}

rpl::producer<Data::ExportResult> Service::exportResults() const {
	return _exportResults.events();
}

rpl::producer<QString> Service::groupCreated() const {
	return _groupCreated.events();
}

auto Service::editHistoryLoaded() const
-> rpl::producer<Data::EditHistory> {
	return _editHistoryLoaded.events();
}

auto Service::pinnedMessages() const
-> rpl::producer<Data::PinnedMessages> {
	return _pinnedMessages.events();
}

rpl::producer<QString> Service::groupJoined() const {
	return _groupJoined.events();
}

rpl::producer<Data::GroupLink> Service::groupLinks() const {
	return _groupLinks.events();
}

auto Service::callLinksLoaded() const
-> rpl::producer<std::vector<Data::CallLink>> {
	return _callLinksLoaded.events();
}

rpl::producer<QCborMap> Service::callEvents() const {
	return _callEvents.events();
}

auto Service::callsLoaded() const
-> rpl::producer<std::vector<Data::CallRecord>> {
	return _callsLoaded.events();
}

rpl::producer<QString> Service::conversationCleared() const {
	return _conversationCleared.events();
}

rpl::producer<Data::TypingUpdate> Service::typingUpdates() const {
	return _typingUpdates.events();
}

rpl::producer<Data::SearchResults> Service::searchResults() const {
	return _searchResults.events();
}

rpl::producer<QString> Service::errors() const {
	return _errors.events();
}

} // namespace Core
