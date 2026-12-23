// This file is part of Shingo, a native Signal client.
#pragma once

namespace Data {

enum class ConnectionState {
	Offline,
	Connecting,
	Updating,
	Online,
	// The phone took this device off the account.
	Unlinked,
	// Signal doesn't take this version of Shingo anymore.
	Expired,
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
	// Reactions someone else made here that we haven't seen yet, and edits
	// of messages we read.
	int unreadReactions = 0;
	int unreadEdits = 0;
	QString preview;
	QString previewMedia;
	QString previewAuthor;
	int members = 0;
	bool left = false;
	bool muted = false;
	uint64 mutedUntil = 0;
	// What comes through a muted chat nevertheless, as set on the phone:
	// calls and, in groups, mentions of us and replies to us.
	bool notifyCalls = false;
	bool notifyMentions = true;
	bool notifyReplies = true;
	int expireTimer = 0; // Seconds after which new messages disappear.
	VerifiedState verified = VerifiedState::Default;
	// Whose safety number changed after we verified it, or as we were
	// sending: sending to them waits for the user's OK.
	std::vector<QString> untrusted;
	bool heldUp = false; // Something we wrote here waits for that OK.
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

	// An admin ended the group for good: what's in it stays, but nothing
	// more comes. We're not in it then.
	bool ended = false;
	// Our place in a group.
	bool admin = false;
	// The only admin while others are in it: leaving takes choosing a new
	// admin first.
	bool lastAdmin = false;
	// Invited and not answered yet.
	bool invited = false;
	// Asked to join through the group link, waiting for an admin.
	bool requesting = false;
	// May change the name, avatar, description and timer.
	bool canEdit = false;
	bool canAddMembers = false;
	// Only admins may edit the group, add members or send messages.
	bool editAdminsOnly = false;
	bool addAdminsOnly = false;
	bool announcementsOnly = false;

	// Whether what we do to its messages gets to the others.
	[[nodiscard]] bool reachable() const {
		return !left && !blocked && accepted;
	}
	[[nodiscard]] bool canWrite() const {
		return reachable() && (!announcementsOnly || admin);
	}
	[[nodiscard]] bool callsRing() const {
		return !blocked && (!muted || notifyCalls);
	}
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
	// An audio attachment's loudness, a byte per bar from 0 to 255.
	QByteArray waveform;
	// An audio or video attachment's length in seconds, 0 if unknown.
	double duration = 0.;
	// A picture of a video's first frame, once we made one.
	QString thumbnail;

	[[nodiscard]] bool visual() const {
		return (kind == AttachmentKind::Image)
			|| (kind == AttachmentKind::Gif)
			|| (kind == AttachmentKind::Sticker);
	}
	// Signal sends most GIFs as MP4 video.
	[[nodiscard]] bool video() const {
		return (kind == AttachmentKind::Video)
			|| ((kind == AttachmentKind::Gif)
				&& !contentType.startsWith(u"image/"_q));
	}
	[[nodiscard]] bool audio() const {
		return (kind == AttachmentKind::Voice)
			|| (kind == AttachmentKind::Audio);
	}
	// Photos and videos shown in the bubble; files are a row with an icon.
	[[nodiscard]] bool shownInline() const {
		switch (kind) {
		case AttachmentKind::Image:
		case AttachmentKind::Sticker:
		case AttachmentKind::Gif:
		case AttachmentKind::Video:
			return true;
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

// What a group link shows before joining, or why it can't be used.
struct GroupLink {
	QString url;
	QString conversationId;
	QString title;
	QString description;
	int memberCount = 0;
	// An admin has to let us in.
	bool approval = false;
	// We asked to join already.
	bool requested = false;
	// We're in it already.
	bool member = false;
	QString avatar;
	// "revoked", "banned", "ended" or "failed"; empty when it can be used.
	QString error;
};

// Who may edit a group, add members and send messages: only admins or
// all members; what's unset stays.
struct GroupPermissions {
	std::optional<bool> editAdminsOnly;
	std::optional<bool> addAdminsOnly;
	std::optional<bool> sendAdminsOnly;
};

// Changes to a group's name, description and avatar; what's unset stays.
struct GroupEdit {
	std::optional<QString> title;
	// Empty removes it.
	std::optional<QString> description;
	// An image file under tmp/, or empty to remove it.
	std::optional<QString> avatar;
};

// What playing an attachment found out that its sender's app didn't say.
struct AttachmentMedia {
	QByteArray waveform;
	double duration = 0.;
	// A video's first frame, as a JPEG.
	QByteArray thumbnail;
	QSize dimensions;
};

// Photos and videos for the viewer: an album or a chat's media, from the
// one clicked.
struct MediaGallery {
	std::vector<Attachment> items;
	int index = 0;
};

// What a message we send replies to, with a picture of it for the quote
// under tmp/, empty when it has none.
struct OutgoingQuote {
	int64 id = 0;
	QString thumbnail;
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

// Someone's choice in a poll.
struct PollVote {
	QString voter;
	std::vector<int> options;
};

// A question with options members vote on, until its author ends it.
struct Poll {
	QString question;
	std::vector<QString> options;
	bool allowMultiple = false;
	bool ended = false;
	std::vector<PollVote> votes;
};

// A number, email or address on a shared contact, with what it is:
// "mobile", "work", or the sharer's own label.
struct ContactEntry {
	QString value;
	QString label;
};

// A contact card someone shared.
struct SharedContact {
	QString name;
	QString organization;
	std::vector<ContactEntry> numbers;
	std::vector<ContactEntry> emails;
	std::vector<ContactEntry> addresses;
	std::optional<Attachment> avatar;
	// The chat "Message" opens; empty when they aren't on Signal as far
	// as we know.
	QString chat;
};

struct Message {
	int64 id = 0;
	QString conversationId;
	QString author;
	bool outgoing = false;
	uint64 sentAt = 0;
	QString body;
	MessageStatus status = MessageStatus::Sent;
	bool sendAgain = false; // It wasn't sent and can be tried again.
	bool service = false;
	// A notice to hear about like about a message: one that got lost.
	bool alert = false;
	bool unread = false; // When it was loaded.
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
	// A voice message we played, here or on another device.
	bool viewed = false;
	// The body is its question.
	std::optional<Poll> poll;
	// The body is its name.
	std::optional<SharedContact> contact;
	// A photo or video that opens once; with `viewed`, or without its
	// attachment, it's gone.
	bool viewOnce = false;
	// The group admin who deleted it for everyone, if not its author.
	QString deletedBy;
	// For a notice that a message was pinned: that message, 0 without.
	int64 noticeTarget = 0;
};

// Someone reacted to a message of ours.
struct Reacted {
	QString conversationId;
	QString reactor;
	QString emoji;
	Message message;
};

// A chat's pinned message.
struct PinnedMessage {
	Message message;
	uint64 pinnedAt = 0;
	// When it unpins itself, 0 for never.
	uint64 expiresAt = 0;
};

// A chat's pinned messages, the newest pin first.
struct PinnedMessages {
	QString conversationId;
	std::vector<PinnedMessage> pins;
};

// What a view-once message is called in lists and replies, like
// Signal-Desktop's message--getDescription--disappearing-*.
[[nodiscard]] inline QString ViewOnceLabel(const Message &message) {
	if (message.attachments.empty()) {
		return u"View-once media"_q;
	}
	const auto &attachment = message.attachments.front();
	return (attachment.video() || attachment.kind == AttachmentKind::Gif)
		? u"View-once video"_q
		: u"View-once photo"_q;
}

// An edited message's versions, the newest first.
struct EditHistory {
	int64 messageId = 0;
	struct Revision {
		uint64 sentAt = 0;
		QString body;
		std::vector<BodyRange> bodyRanges;
	};
	std::vector<Revision> revisions;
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

// Someone invited to a group who hasn't joined yet.
struct GroupInvited {
	// Their ACI, or their PNI when invited by phone number.
	QString id;
	QString addedBy;

	friend bool operator==(const GroupInvited &, const GroupInvited &) = default;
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
	std::vector<GroupInvited> invited;
	// Who asked to join through the group link.
	std::vector<QString> requests;
	// The group's signal.group link, when it's on.
	QString link;
	// Joining through the link needs an admin's approval.
	bool linkApproval = false;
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

// Which of a chat's messages to load: as many as asked for, or that many
// on each side of the one named.
struct MessagesPage {
	enum class Type : uchar {
		Opening, // At the oldest unread one, or the newest without any.
		Newest,
		Before,
		After,
		Around,
	};
	Type type = Type::Opening;
	int64 id = 0;

	friend inline bool operator==(
		const MessagesPage &,
		const MessagesPage &) = default;
};

struct MessagesSlice {
	QString conversationId;
	MessagesPage page;
	std::vector<Message> messages; // The oldest first.
	bool older = false; // Whether the chat has more before these,
	bool newer = false; // and after them.
	int64 unread = 0; // The oldest unread one, when opening.
};

} // namespace Data
