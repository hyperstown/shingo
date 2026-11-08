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

enum class VerifiedState {
	Default,
	Verified,
	Unverified, // Verified, then the key changed.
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
	uint64 mutedUntil = 0;
	int expireTimer = 0; // Seconds after which new messages disappear.
	VerifiedState verified = VerifiedState::Default;
	// Whose safety number changed after we verified it: sending to them
	// waits for the user's OK.
	std::vector<QString> untrusted;
	bool archived = false; // Until a new message comes.
	int pinned = 0; // Its place among the pinned chats, from 1.
	bool markedUnread = false; // Until it's opened.
	// In our contacts: in the phone's address book or sharing our profile.
	bool contact = false;
	// Their messages are dropped, and we can't write to them.
	bool blocked = false;
	// No message request: until it's accepted, the chat asks to accept,
	// block or delete it instead of having a composer.
	bool accepted = true;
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
	// Photos we draw ourselves; the rest open in another app.
	[[nodiscard]] bool shownInline() const {
		switch (kind) {
		case AttachmentKind::Image:
		case AttachmentKind::Sticker:
			return true;
		case AttachmentKind::Gif:
			// Signal sends most GIFs as MP4 video, which we can't show yet.
			return contentType.startsWith(u"image/"_q);
		default:
			return false;
		}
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

// What a link in a message is, as the sender's app saw it.
struct LinkPreview {
	QString url;
	QString domain;
	QString title;
	QString description;
	uint64 date = 0;
	std::optional<Attachment> image;
};

// A preview over the composer, sent along with the text.
struct OutgoingLinkPreview {
	QString url;
	QString title;
	QString description;
	uint64 date = 0;
	std::optional<OutgoingFile> image;
	// While editing: the message's own preview, sent again as it is.
	bool existing = false;
};

enum class TextStyle {
	Bold,
	Italic,
	Spoiler,
	Strikethrough,
	Monospace,
};

// A style or a mention over part of a message's body, in UTF-16 units.
struct BodyRange {
	int start = 0;
	int length = 0;
	QString mention; // The mentioned person, over a U+FFFC.
	std::optional<TextStyle> style;

	friend bool operator==(const BodyRange &, const BodyRange &) = default;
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

// A call as its chat shows it, from the call history.
struct CallItem {
	enum class Status {
		Pending,
		Accepted,
		Missed,
		Declined,
	};
	int64 callId = 0;
	bool group = false;
	// A call link's call, which has no chat.
	bool adhoc = false;
	bool video = false;
	bool incoming = false;
	Status status = Status::Pending;
	// How long it went on here, 0 if we don't know.
	crl::time duration = 0;
};

// A call in the list of all calls.
struct CallRecord {
	// A chat, or a call link's room id.
	QString peerId;
	uint64 timestamp = 0;
	CallItem call;
};

// A link to a call of its own, without a group, as Signal has them.
struct CallLink {
	// In hex.
	QString roomId;
	QByteArray rootKey;
	// Makes us its admin; empty when we aren't.
	QByteArray adminKey;
	QString name;
	// "none", "admin_approval", or empty until the call server is asked.
	QString restrictions;
	bool revoked = false;
	// When the call server drops it, 0 if we don't know.
	uint64 expiration = 0;

	friend inline bool operator==(
		const CallLink &,
		const CallLink &) = default;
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
	int expireTimer = 0;
	uint64 expiresAt = 0; // Once its countdown started.
	std::vector<BodyRange> bodyRanges;
	// A call rather than something written.
	std::optional<CallItem> call;
	std::optional<LinkPreview> linkPreview;
	// Something Shingo can't show yet, like a poll; the body says what.
	bool unsupported = false;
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

// Someone started or stopped typing on one of their devices.
struct TypingUpdate {
	QString conversationId;
	QString sender;
	int device = 0;
	bool started = false;
};

struct MessageRemoved {
	QString conversationId;
	int64 messageId = 0;
};

struct GroupMember {
	QString id;
	bool admin = false;

	friend bool operator==(const GroupMember &, const GroupMember &) = default;
};

// What the chat info panel shows besides the conversation itself.
struct ConversationInfo {
	QString conversationId;
	QString about;
	// Our nickname for someone and note about them.
	QString nicknameGiven;
	QString nicknameFamily;
	QString note;
	QString description;
	std::vector<GroupMember> members;
	// The groups we're in with this person, the most active first.
	std::vector<QString> commonGroups;
	int photos = 0;
	int videos = 0;
	int files = 0;
	int voice = 0;

	friend bool operator==(
		const ConversationInfo &,
		const ConversationInfo &) = default;
};

enum class MediaKind {
	Photos,
	Videos, // And GIFs.
	Files, // And music.
	Voice,
};

struct MediaItem {
	int64 messageId = 0;
	uint64 sentAt = 0;
	Attachment attachment;
};

struct SharedMedia {
	QString conversationId;
	MediaKind kind = MediaKind::Photos;
	std::vector<MediaItem> items;
};

// Empty digits until we have the contact's key.
struct SafetyNumber {
	QString conversationId;
	QString digits;
	QByteArray qr;
	VerifiedState verified = VerifiedState::Default;
};

// A message the chat list's search found.
struct SearchResult {
	int64 messageId = 0;
	QString conversationId;
	QString author;
	bool outgoing = false;
	uint64 sentAt = 0;
	QString text; // As shown: mentions spelled out, spoilers hidden.
};

struct SearchResults {
	QString query;
	QString conversationId; // Empty for a search in every chat.
	std::vector<SearchResult> results;
};

// What "Export chat history" writes, like Telegram's export settings.
struct ExportOptions {
	bool photos = true;
	bool videos = false;
	bool voiceMessages = false;
	bool stickers = false;
	bool gifs = false;
	bool files = false;
	int64 sizeLimit = 8 * 1024 * 1024; // Not for photos and stickers.
	bool html = true;
	bool json = false;
};

enum class ExportStep {
	Downloading,
	Copying,
	Writing,
};

struct ExportProgress {
	QString conversationId;
	ExportStep step = ExportStep::Downloading;
	int done = 0;
	int total = 0;
};

// A finished export, or why it failed.
struct ExportResult {
	QString conversationId;
	QString path; // The page or file to open.
	QString folder;
	int files = 0;
	int64 size = 0;
	QString error;
};

struct MessagesSlice {
	QString conversationId;
	std::optional<int64> beforeId;
	std::vector<Message> messages;
};

} // namespace Data
