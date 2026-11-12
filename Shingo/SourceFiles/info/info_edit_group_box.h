// This file is part of Shingo, a native Signal client.
#pragma once

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Info {

// Signal-Desktop's "Edit group": the group's photo, name and description,
// saved together.
void EditGroupBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const QString &id,
	const QString &description);

// Signal-Desktop's group Permissions: who can edit the group, add
// members and send messages, all members or only admins.
void GroupPermissionsBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const QString &id);

} // namespace Info
