// This file is part of Shingo, a native Signal client.
#pragma once

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Spelling {

// Telegram's Manage dictionaries: every language we can download, to
// download and turn on or off; right-click removes a downloaded one.
void ManageDictionariesBox(not_null<Ui::GenericBox*> box);

} // namespace Spelling
