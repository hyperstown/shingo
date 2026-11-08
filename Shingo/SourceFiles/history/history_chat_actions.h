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

// Asks, then blocks a message request, or deletes it if `deleting`;
// `done` runs then.
void ConfirmRejectRequest(
	not_null<Data::Session*> session,
	const QString &id,
	bool deleting,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox,
	Fn<void()> done);

} // namespace History
