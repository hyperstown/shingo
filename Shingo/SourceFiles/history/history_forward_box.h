// This file is part of Shingo, a native Signal client.
#pragma once

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
} // namespace Ui

namespace History {

// Picks the chat to forward messages to: a search field over the chats,
// then the rest of the contacts.
void ForwardBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	Fn<void(QString conversationId)> chosen);

} // namespace History
