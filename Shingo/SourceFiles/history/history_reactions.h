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

// The quick reactions as Signal-Desktop's getPreferredReactionEmoji makes
// them: the ones picked on the phone, with the defaults where a slot
// isn't an emoji. With the setting on, the ones we reacted with last go
// first, and the preferred ones fill the rest.
[[nodiscard]] std::vector<QString> QuickReactions(
	const std::vector<QString> &preferred);

// We reacted with `emoji`, which goes first among the recent ones.
void RememberReaction(const QString &emoji);

// The quick reactions at the top of a message's context menu, with ours
// highlighted, like Signal's: after them comes our reaction if it isn't
// one of them, or a button for any emoji. `picked` gets the emoji
// clicked, `more` where the button is on the screen.
[[nodiscard]] base::unique_qptr<Ui::Menu::ItemBase> CreateReactionsStrip(
	not_null<Ui::PopupMenu*> menu,
	std::vector<QString> reactions,
	const QString &chosen,
	Fn<void(QString emoji)> picked,
	Fn<void(QPoint globalPosition)> more);

} // namespace History
