// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/unique_qptr.h"
#include "data/data_types.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class PopupMenu;
namespace Menu {
class ItemBase;
} // namespace Menu
} // namespace Ui

namespace History {

// The rows at the bottom of a message's context menu, like Telegram's.

// "✎ yesterday at 21:29" for an edited message.
[[nodiscard]] base::unique_qptr<Ui::Menu::ItemBase> CreateEditedAction(
	not_null<Ui::PopupMenu*> menu,
	uint64 editedAt);

// When they read our message in a chat: "✓✓ today at 12:34".
[[nodiscard]] base::unique_qptr<Ui::Menu::ItemBase> CreateReadAction(
	not_null<Ui::PopupMenu*> menu,
	not_null<Data::Session*> session,
	const Data::Message &message);

// Who reacted to a message in a group: "3 Reactions" with their
// userpics, which opens the list of who reacted with what.
[[nodiscard]] base::unique_qptr<Ui::Menu::ItemBase> CreateReactionsAction(
	not_null<Ui::PopupMenu*> menu,
	not_null<Data::Session*> session,
	const Data::Message &message);

// Who saw our message in a group: "3 Seen" with their userpics, which
// opens the list of who got and read it, and when.
[[nodiscard]] base::unique_qptr<Ui::Menu::ItemBase> CreateSeenAction(
	not_null<Ui::PopupMenu*> menu,
	not_null<Data::Session*> session,
	const Data::Message &message);

} // namespace History
