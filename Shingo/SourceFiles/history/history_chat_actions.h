// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class BoxContent;
} // namespace Ui

namespace History {

// What both the chat's menu and the chat list's menu do to a chat.

// Asks, then deletes the chat's messages on all our devices.
void ConfirmClearHistory(
	not_null<Data::Session*> session,
	const QString &id,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox);

// Asks, then deletes the chat on all our devices; `deleted` runs then.
void ConfirmDeleteChat(
	not_null<Data::Session*> session,
	const QString &id,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox,
	Fn<void()> deleted);

// Asks, then leaves a group or declines its invitation. The last admin
// is told to choose another first.
void ConfirmLeaveGroup(
	not_null<Data::Session*> session,
	const QString &id,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox);

// Asks, then takes back our request to join a group through its link.
void ConfirmCancelJoinRequest(
	not_null<Data::Session*> session,
	const QString &id,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox);

// Asks, then blocks a group and leaves it, or unblocks it.
void ConfirmBlockGroup(
	not_null<Data::Session*> session,
	const QString &id,
	bool blocked,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox);

// Asks, then blocks a message request, or deletes it if `deleting`; a
// group's is left. `done` runs then.
void ConfirmRejectRequest(
	not_null<Data::Session*> session,
	const QString &id,
	bool deleting,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox,
	Fn<void()> done);

} // namespace History
