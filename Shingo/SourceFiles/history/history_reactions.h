// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/unique_qptr.h"

namespace Ui {
class PopupMenu;
namespace Menu {
class ItemBase;
} // namespace Menu
} // namespace Ui

namespace History {

// Signal's default reactions, from Signal-Desktop's ts/axo/emoji.std.ts.
[[nodiscard]] const std::vector<QString> &DefaultReactions();

// The quick reactions at the top of a message's context menu, with ours
// highlighted. `picked` gets the emoji clicked.
[[nodiscard]] base::unique_qptr<Ui::Menu::ItemBase> CreateReactionsStrip(
	not_null<Ui::PopupMenu*> menu,
	const QString &chosen,
	Fn<void(QString emoji)> picked);

} // namespace History
