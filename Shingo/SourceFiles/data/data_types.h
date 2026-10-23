// This file is part of Shingo, a native Signal client.
#pragma once

namespace Data {

enum class ConnectionState {
	Offline,
	Connecting,
	Updating,
	Online,
};

enum class MessageStatus {
	Sending,
	Failed,
	Sent,
	Delivered,
	Read,
};

// A conversation, or just a contact when lastActivity is zero.
struct Conversation {
	QString id;
	bool group = false;
	QString title;
	QString phone;
	QString avatar;
	uint64 lastActivity = 0;
	int unread = 0;
	QString preview;
	QString previewMedia;
	QString previewAuthor;
	int members = 0;
	bool left = false;
	bool muted = false;
};

enum class AttachmentKind {
	Image,
	Gif,
	Sticker,
	Video,
	Voice,
	Audio,
	File,
};

enum class AttachmentState {
	Pending,
	Queued,
	Downloading,
	Ready,
	Failed,
	Uploading,
};

struct Attachment {
	int64 id = 0;
	AttachmentKind kind = AttachmentKind::File;
	QString contentType;
	QString fileName;
	int64 size = 0;
	QSize dimensions;
	QString blurHash;
	QString path;
	AttachmentState state = AttachmentState::Pending;

	[[nodiscard]] bool visual() const {
		return (kind == AttachmentKind::Image)
			|| (kind == AttachmentKind::Gif)
			|| (kind == AttachmentKind::Sticker);
	}
	[[nodiscard]] bool loading() const {
		return (state == AttachmentState::Queued)
			|| (state == AttachmentState::Downloading)
			|| (state == AttachmentState::Uploading);
	}
};

// A file to send, described the way the core wants it.
struct OutgoingFile {
	QString path;
	QString contentType;
	QString fileName;
	QSize dimensions;
};

struct Reaction {
	QString emoji;
	std::vector<QString> reactors;
	bool chosen = false; // One of the reactors is us.
};

// A reply's view of the message it quotes.
struct Quote {
	int64 messageId = 0; // The quoted message here, 0 if we don't have it.
	QString author;
	QString text;
	QString media;
	QString thumbnail;
};

struct Message {
	int64 id = 0;
	QString conversationId;
	QString author;
	bool outgoing = false;
	uint64 sentAt = 0;
	QString body;
	MessageStatus status = MessageStatus::Sent;
	bool service = false;
	bool edited = false;
	uint64 editedAt = 0;
	// Deleted for everyone by its author; only a notice remains.
	bool deleted = false;
	std::vector<Attachment> attachments;
	std::optional<Quote> quote;
	std::vector<Reaction> reactions;
};

// One recipient's receipts for one of our messages, in milliseconds.
struct Receipt {
	QString recipient;
	uint64 deliveredAt = 0;
	uint64 readAt = 0;
};

struct MessageReceipts {
	int64 messageId = 0;
	std::vector<Receipt> receipts;
};

struct MessageRemoved {
	QString conversationId;
	int64 messageId = 0;
};

struct MessagesSlice {
	QString conversationId;
	std::optional<int64> beforeId;
	std::vector<Message> messages;
};

} // namespace Data
