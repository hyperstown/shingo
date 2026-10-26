// This file is part of Shingo, a native Signal client.
#pragma once

namespace Ui {

class PopupMenu;

// Signal's choices for muting a chat, from Signal-Desktop's
// ts/util/getMuteOptions.std.ts. `mute` gets when the mute ends, in
// milliseconds.
void FillMuteMenu(not_null<PopupMenu*> menu, Fn<void(uint64)> mute);

} // namespace Ui
