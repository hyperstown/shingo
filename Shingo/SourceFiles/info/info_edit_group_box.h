// This file is part of Shingo, a native Signal client.
#pragma once

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
class RpWidget;
} // namespace Ui

namespace Info {

// A group's picture over the box, Telegram's camera on it to choose one
// or remove it. `changed` gets the new picture under tmp/, or an empty
// path once it's removed. The initials take `title` when repainted.
not_null<Ui::RpWidget*> AddGroupPhoto(
	not_null<Ui::GenericBox*> box,
	QImage current,
	const QString &id,
	Fn<QString()> title,
	Fn<void(QString)> changed);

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
