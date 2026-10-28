// This file is part of Shingo, a native Signal client.
#pragma once

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Contacts {

// Telegram's "Contacts": everyone in our contacts, searchable; picking
// someone opens the chat with them.
void ContactsBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	Fn<void(QString conversationId)> chosen);

} // namespace Contacts
