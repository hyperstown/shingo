// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class BoxContent;
class GenericBox;
} // namespace Ui

namespace Contacts {

// Telegram's New Group: the members from our contacts, then the name.
void NewGroupBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox);

// Signal-Desktop's "Add members": contacts who aren't in the group or
// invited to it, several at once.
void AddMembersBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const QString &groupId,
	std::vector<QString> inside);

} // namespace Contacts
