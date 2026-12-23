// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/weak_ptr.h"
#include "data/data_text.h"

class QCborMap;
struct ShingoCore;

namespace Core {

enum class State {
	Starting,
	NeedsLinking,
	// Unlinked, and the user links this device again.
	Relinking,
	// The phone's messages come in after linking, before anything else.
	Transferring,
	Linked,
};

struct AccountInfo {
	QString aci;
	QString number;
	int deviceId = 0;
	QString deviceName;
};

struct SelfProfile {
	QString name;
	QString givenName;
	QString familyName;
	QString about;
	QString aboutEmoji;
	QString username;
	QString number;
	QImage avatar;
};

// Settings that go for all of the account's devices, set on the phone.
struct PhoneSettings {
	bool linkPreviews = false;
	// Seconds after which messages disappear in the chats we start.
	int defaultTimer = 0;

	friend inline bool operator==(
		const PhoneSettings &,
		const PhoneSettings &) = default;
};

struct LinkFailure {
	bool expired = false;
	// It isn't the account whose chats are here.
	bool otherAccount = false;
	QString reason;
};

struct TransferProgress {
	enum class Step {
		Waiting,
		Downloading,
		Processing,
	};
	Step step = Step::Waiting;
	int64 current = 0;
	int64 total = 0;

	friend inline bool operator==(
		const TransferProgress &,
		const TransferProgress &) = default;
};

struct TransferFailure {
	// Otherwise only linking again helps.
	bool retriable = false;
	QString reason;
};

// What a link's website says about it, for the preview over the composer.
struct FetchedLinkPreview {
	QString url;
	// False when the link has no preview.
	bool found = false;
	QString title;
	QString description;
	uint64 date = 0;
	// The picture as the website has it, under tmp/.
	QString image;
	QString imageType;
};

// Signal's server may want a captcha before it takes more messages from
// us, which wait then.
enum class CaptchaState {
	NotNeeded,
	Needed,
	// The server looks at the one the user solved.
	Checking,
	Solved,
	Failed,
};

enum class MessageRequestAnswer {
	Accept,
	Block,
	Delete,
};

// Owns the Rust core. Commands are sent as CBOR maps; events come back on
// the main thread and are fanned out into typed rpl streams.
class Service final : public base::has_weak_ptr {
public:
	explicit Service(const QString &dataPath);
	~Service();

	[[nodiscard]] bool valid() const;
	// Why the core didn't start, when it didn't.
	[[nodiscard]] QString startError() const;

	[[nodiscard]] State state() const;
	[[nodiscard]] rpl::producer<State> stateValue() const;
	[[nodiscard]] const AccountInfo &account() const;
	// Our device was renamed on the phone.
	[[nodiscard]] rpl::producer<> accountChanges() const;
	[[nodiscard]] const SelfProfile &selfProfile() const;
	[[nodiscard]] rpl::producer<> selfProfileChanges() const;
	// The quick reactions picked on the phone, as stored there: slots that
	// aren't an emoji take Signal's defaults.
	[[nodiscard]] const std::vector<QString> &preferredReactions() const;
	[[nodiscard]] PhoneSettings phoneSettings() const;
	[[nodiscard]] rpl::producer<PhoneSettings> phoneSettingsValue() const;

	void startLinking(const QString &deviceName);
	void cancelLinking();
	// Links this device again once it's unlinked. The chats here stay with
	// `keep`, otherwise the phone's messages replace them.
	void relink(bool keep);
	void cancelRelinking();
	[[nodiscard]] rpl::producer<QString> linkUrls() const;
	[[nodiscard]] rpl::producer<LinkFailure> linkFailures() const;

	[[nodiscard]] rpl::producer<TransferProgress> transferProgressValue() const;
	[[nodiscard]] rpl::producer<TransferFailure> transferFailures() const;
	void retryTransfer();
	// Unlinks and forgets everything, then linking starts over.
	void cancelTransfer();

	[[nodiscard]] rpl::producer<Data::ConnectionState> connectionStateValue() const;
	// What's here can only be read then.
	[[nodiscard]] bool unlinked() const;
	// New messages so far while catching up, 0 once it's done.
	[[nodiscard]] rpl::producer<int> catchingUpValue() const;

	// Events come in batches, up to thousands when catching up: what's
	// costly to redo for each, like sorting the chats or laying out the
	// history, waits while this is true for eventsHandled().
	[[nodiscard]] bool handlingEvents() const;
	[[nodiscard]] rpl::producer<> eventsHandled() const;
	// Calls `callback` now, or once after the batch of events being
	// handled, however often that asks for it.
	[[nodiscard]] Fn<void()> afterEvents(
		Fn<void()> callback,
		rpl::lifetime &lifetime);

	void loadConversations();
	void loadMessages(
		const QString &conversationId,
		Data::MessagesPage page,
		int limit);
	// We read the chat up to a message, or all of it.
	void markRead(
		const QString &conversationId,
		std::optional<int64> until = std::nullopt);
	void sendText(
		const QString &conversationId,
		const Data::FormattedText &text,
		const Data::OutgoingQuote &quote = {},
		const std::optional<Data::OutgoingLinkPreview> &preview = {});
	// Answered by linkPreviewFetched().
	void fetchLinkPreview(const QString &url);
	[[nodiscard]] auto linkPreviewFetched() const
		-> rpl::producer<FetchedLinkPreview>;
	// `viewOnce` sends one photo or video to open once, without a caption
	// or quote.
	void sendFiles(
		const QString &conversationId,
		const Data::FormattedText &caption,
		const std::vector<Data::OutgoingFile> &files,
		const Data::OutgoingQuote &quote = {},
		bool viewOnce = false);
	// A voice message: 16-bit mono samples in a file under tmp/, which the
	// core encodes like Signal's and then removes.
	void sendVoice(
		const QString &conversationId,
		const QString &path,
		int sampleRate,
		const Data::OutgoingQuote &quote);
	void forwardMessages(
		const std::vector<int64> &messageIds,
		const std::vector<QString> &conversationIds);
	void downloadAttachment(int64 attachmentId);
	void deleteMessages(const std::vector<int64> &messageIds, bool forEveryone);
	// The preview the composer has; none takes the message's away.
	void editMessage(
		int64 messageId,
		const Data::FormattedText &text,
		const std::optional<Data::OutgoingLinkPreview> &preview);
	void loadReceipts(int64 messageId);
	// Replaces our reaction to a message; an empty emoji takes it back.
	void react(int64 messageId, const QString &emoji);
	void loadInfo(const QString &conversationId);
	void loadMedia(const QString &conversationId, Data::MediaKind kind);
	// Only on this computer; 0 unmutes.
	void setMutedUntil(const QString &conversationId, uint64 until);
	// Like muting, these stay on this computer: the storage service that
	// syncs them is read only for us.
	void setArchived(const QString &conversationId, bool archived);
	void setPinned(const QString &conversationId, bool pinned);
	void setMarkedUnread(const QString &conversationId, bool unread);
	// Blocking and unblocking go to our other devices too, like reports.
	// Accepting shares our profile there and sends read receipts from
	// then on; our other devices learn the answer.
	void answerMessageRequest(
		const QString &conversationId,
		MessageRequestAnswer answer);
	void setBlocked(const QString &conversationId, bool blocked);
	// Reports someone's latest messages as spam, blocking them if `block`.
	void reportSpam(const QString &conversationId, bool block);
	// Our nickname for someone and note about them, kept on this computer
	// as the storage service is read only for us. Empty clears them.
	void setNickname(
		const QString &conversationId,
		const QString &given,
		const QString &family,
		const QString &note);
	// The disappearing message timer of a 1:1 chat, 0 for off.
	void setTimer(const QString &conversationId, int seconds);
	void sendTyping(const QString &conversationId, bool started);
	void sendPoll(
		const QString &conversationId,
		const QString &question,
		const std::vector<QString> &options,
		bool allowMultiple);
	// Our choice in a poll, none to take our vote back.
	void votePoll(int64 messageId, const std::vector<int> &options);
	// Ends a poll of ours.
	void endPoll(int64 messageId);
	// "Message" on a shared contact: makes the chat with them, if needed.
	void messageSharedContact(int64 messageId);
	// A view-once photo or video was opened, so it's erased now.
	void openViewOnce(int64 messageId);
	// Leaves a group, or declines being invited to it. The last admin
	// makes `newAdmin` one first.
	void leaveGroup(
		const QString &conversationId,
		const QString &newAdmin = QString());
	// Adds people, or invites the ones the group can't add yet.
	void addGroupMembers(
		const QString &conversationId,
		const std::vector<QString> &members);
	// Removes a member, or takes back an invitation.
	void removeGroupMember(
		const QString &conversationId,
		const QString &member);
	void setGroupAdmin(
		const QString &conversationId,
		const QString &member,
		bool admin);
	void setGroupPermissions(
		const QString &conversationId,
		const Data::GroupPermissions &permissions);
	// Lets someone who asked through the group link in, or not.
	void answerJoinRequest(
		const QString &conversationId,
		const QString &member,
		bool approve);
	// The group link on or off, with or without the admins' approval;
	// `reset` makes a new link.
	void setGroupLink(
		const QString &conversationId,
		bool enabled,
		bool approval,
		bool reset);
	// Answered with groupLinks().
	void loadGroupLink(const QString &url);
	// Joins through a group link, or asks to; then groupJoined().
	void joinGroup(const QString &url);
	void updateGroup(
		const QString &conversationId,
		const Data::GroupEdit &edit);
	// What playing an attachment found out, for the core to keep.
	void setAttachmentMedia(
		int64 attachmentId,
		const Data::AttachmentMedia &media);
	// We played a voice message.
	void markViewed(int64 messageId);
	// Answered with editHistoryLoaded().
	void loadEditHistory(int64 messageId);
	// Answered with pinnedMessages(), which also tells of changes.
	void loadPinnedMessages(const QString &conversationId);
	// For this long, or for good with 0.
	void pinMessage(int64 messageId, int durationSeconds);
	void unpinMessage(int64 messageId);
	// In every chat, or only in `conversationId`.
	void searchMessages(
		const QString &query,
		const QString &conversationId = QString());
	void loadSafetyNumber(const QString &conversationId);
	void setVerified(const QString &conversationId, bool verified);
	// Sends to people whose safety number changed anyway.
	void approveSafetyNumbers(const QString &conversationId);
	// Or not: what waits in the chat isn't sent.
	void declineSafetyNumbers(const QString &conversationId);
	// Sends a message that couldn't be sent again.
	void sendAgain(int64 messageId);
	// Fires each time one is needed, also when it already was.
	[[nodiscard]] rpl::producer<CaptchaState> captchaStateValue() const;
	void answerCaptcha(const QString &captcha);
	// Deletes every message of a chat, here and on our other devices. The
	// chat stays in the list if `keepInList`, like Telegram's "Clear
	// history"; otherwise it leaves it, like Signal's "Delete chat".
	void deleteConversation(const QString &conversationId, bool keepInList);
	// Writes a chat's history into a new folder in `directory`, with the
	// files it should have downloaded first. One export runs at a time.
	void exportChat(
		const QString &conversationId,
		const QString &directory,
		const Data::ExportOptions &options);
	// Stops the export, which then leaves nothing behind.
	void cancelExport();
	// Creates a group with us as its admin; members whose profile key we
	// don't have are invited. `avatar` is its picture under tmp/, empty for
	// none. The new group comes as groupCreated.
	void createGroup(
		const QString &title,
		const std::vector<QString> &members,
		const QString &avatar = QString());
	// Changes our name and About line on every device; the new profile
	// arrives as selfProfileChanges.
	void setProfile(
		const QString &givenName,
		const QString &familyName,
		const QString &about);
	// Our profile picture from an image file under tmp/, square and at
	// most 512 pixels a side, which the core removes; empty removes the
	// picture. The new one arrives as selfProfileChanges.
	void setAvatar(const QString &path);
	// Sends a 1:1 call's signaling: the calls library's send_signal event.
	void sendCallSignal(const QCborMap &signal);
	// The TURN relays for a call, which come as an ice_servers call event.
	void requestIceServers(int64 callId);
	// The newest calls, as callsLoaded.
	void loadCalls();
	// Deletes every call from the history, here and on our other devices.
	void clearCallHistory();
	// We call someone: they get our profile key first, as call messages
	// don't carry it, like Signal-Desktop's ProfileKeyForCall.
	void shareProfileForCall(const QString &conversationId);
	// Something happened to a call here, for the call history: "started",
	// "ringing", "accepted", "declined", "hangup", "remote_hangup" or
	// "missed". `duration` once it ended after going on for that long.
	void recordCall(
		const QString &peerId,
		int64 callId,
		bool video,
		bool incoming,
		const QString &event,
		crl::time duration = 0);
	// The same for a group's call, which `ringerId` started.
	void recordGroupCall(
		const QString &conversationId,
		int64 callId,
		const QString &ringerId,
		const QString &event);
	// The same for a call link's call; like Signal-Desktop, they never
	// ring and count as incoming.
	void recordCallLinkCall(
		const QString &roomId,
		int64 callId,
		const QString &event);
	// A group call's message from the calls library: its send_call_message
	// or send_call_message_to_group event as it is.
	void sendCallOpaque(const QCborMap &message);
	// What a group's call needs: the members and, with `proof`, the token
	// from the groups server. Comes as a group_call_auth call event.
	void requestGroupCallAuth(const QString &conversationId, bool proof);
	// What a call link's requests to the call server prove, or with
	// `create` that we may make this one. Comes as a call_link_auth call
	// event.
	void requestCallLinkAuth(
		const QString &roomId,
		const QByteArray &rootKey,
		bool create);
	// Keeps a call link; `sync` tells our other devices of one we made.
	void saveCallLink(const Data::CallLink &link, bool sync);
	// Forgets a call link here.
	void deleteCallLink(const QString &roomId);
	// Every call link, as callLinksLoaded.
	void loadCallLinks();
	// Tells the group we joined or left its call, so their apps look.
	void sendGroupCallUpdate(
		const QString &conversationId,
		const QString &eraId);

	[[nodiscard]] auto conversationsLoaded() const
		-> rpl::producer<std::vector<Data::Conversation>>;
	[[nodiscard]] rpl::producer<Data::Conversation> conversationUpdates() const;
	[[nodiscard]] rpl::producer<Data::MessagesSlice> messagesLoaded() const;
	[[nodiscard]] rpl::producer<Data::Message> messageAdded() const;
	// Someone reacted to a message of ours, to notify about.
	[[nodiscard]] rpl::producer<Data::Reacted> reacted() const;
	[[nodiscard]] rpl::producer<Data::Message> messageUpdated() const;
	[[nodiscard]] rpl::producer<Data::MessageRemoved> messageRemoved() const;
	// Many of a chat's messages are gone at once: load it again.
	[[nodiscard]] rpl::producer<QString> conversationCleared() const;
	[[nodiscard]] rpl::producer<Data::TypingUpdate> typingUpdates() const;
	[[nodiscard]] auto receiptsLoaded() const
		-> rpl::producer<Data::MessageReceipts>;
	[[nodiscard]] auto infoLoaded() const
		-> rpl::producer<Data::ConversationInfo>;
	[[nodiscard]] rpl::producer<Data::SharedMedia> mediaLoaded() const;
	[[nodiscard]] auto safetyNumberLoaded() const
		-> rpl::producer<Data::SafetyNumber>;
	[[nodiscard]] rpl::producer<Data::SearchResults> searchResults() const;
	[[nodiscard]] auto exportProgress() const
		-> rpl::producer<Data::ExportProgress>;
	[[nodiscard]] rpl::producer<Data::ExportResult> exportResults() const;
	[[nodiscard]] rpl::producer<QString> groupCreated() const;
	[[nodiscard]] rpl::producer<QString> groupJoined() const;
	[[nodiscard]] auto editHistoryLoaded() const
		-> rpl::producer<Data::EditHistory>;
	[[nodiscard]] auto pinnedMessages() const
		-> rpl::producer<Data::PinnedMessages>;
	[[nodiscard]] rpl::producer<Data::GroupLink> groupLinks() const;
	// What the network says about calls, for the calls library: the
	// call_signal, call_signal_sent, ice_servers, call_opaque,
	// group_call_auth, call_link_auth and group_call_update events as
	// they come.
	[[nodiscard]] rpl::producer<QCborMap> callEvents() const;
	[[nodiscard]] auto callsLoaded() const
		-> rpl::producer<std::vector<Data::CallRecord>>;
	[[nodiscard]] auto callLinksLoaded() const
		-> rpl::producer<std::vector<Data::CallLink>>;
	// Things the user asked for that didn't work, to show as toasts.
	[[nodiscard]] rpl::producer<QString> errors() const;

private:
	static void Wake(void *context);

	void processEvents();
	void handleEvent(const QCborMap &event);
	void send(const QCborMap &command);

	ShingoCore *_core = nullptr;
	QString _startError;
	rpl::variable<State> _state = State::Starting;
	bool _relinkKeeps = false;
	AccountInfo _account;
	rpl::event_stream<> _accountChanges;
	rpl::event_stream<FetchedLinkPreview> _linkPreviewFetched;
	SelfProfile _selfProfile;
	rpl::event_stream<> _selfProfileChanges;
	std::vector<QString> _preferredReactions;
	rpl::variable<PhoneSettings> _phoneSettings;
	rpl::event_stream<QString> _linkUrls;
	rpl::event_stream<LinkFailure> _linkFailures;
	rpl::variable<TransferProgress> _transferProgress;
	rpl::event_stream<TransferFailure> _transferFailures;
	rpl::variable<int> _catchingUp = 0;
	bool _handlingEvents = false;
	rpl::event_stream<> _eventsHandled;
	rpl::variable<Data::ConnectionState> _connectionState
		= Data::ConnectionState::Offline;
	rpl::event_stream<std::vector<Data::Conversation>> _conversationsLoaded;
	rpl::event_stream<Data::Conversation> _conversationUpdates;
	rpl::event_stream<Data::MessagesSlice> _messagesLoaded;
	rpl::event_stream<Data::Message> _messageAdded;
	rpl::event_stream<Data::Reacted> _reacted;
	rpl::event_stream<Data::Message> _messageUpdated;
	rpl::event_stream<Data::MessageRemoved> _messageRemoved;
	rpl::event_stream<QString> _conversationCleared;
	rpl::event_stream<Data::TypingUpdate> _typingUpdates;
	rpl::event_stream<Data::MessageReceipts> _receiptsLoaded;
	rpl::event_stream<Data::ConversationInfo> _infoLoaded;
	rpl::event_stream<Data::SharedMedia> _mediaLoaded;
	rpl::event_stream<Data::SafetyNumber> _safetyNumberLoaded;
	rpl::event_stream<Data::SearchResults> _searchResults;
	rpl::event_stream<Data::ExportProgress> _exportProgress;
	rpl::event_stream<Data::ExportResult> _exportResults;
	rpl::event_stream<QString> _groupCreated;
	rpl::event_stream<QString> _groupJoined;
	rpl::event_stream<Data::EditHistory> _editHistoryLoaded;
	rpl::event_stream<Data::PinnedMessages> _pinnedMessages;
	rpl::event_stream<Data::GroupLink> _groupLinks;
	rpl::event_stream<QCborMap> _callEvents;
	rpl::event_stream<std::vector<Data::CallRecord>> _callsLoaded;
	rpl::event_stream<std::vector<Data::CallLink>> _callLinksLoaded;
	rpl::variable<CaptchaState> _captchaState = CaptchaState::NotNeeded;
	rpl::event_stream<QString> _errors;

};

} // namespace Core
