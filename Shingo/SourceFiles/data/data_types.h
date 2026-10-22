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

struct Conversation {
	QString id;
	bool group = false;
	QString title;
	uint64 lastActivity = 0;
	int unread = 0;
	QString preview;
};

struct Message {
	int64 id = 0;
	QString conversationId;
	QString author;
	bool outgoing = false;
	uint64 sentAt = 0;
	QString body;
	MessageStatus status = MessageStatus::Sent;
};

struct MessagesSlice {
	QString conversationId;
	std::optional<int64> beforeId;
	std::vector<Message> messages;
};

} // namespace Data
