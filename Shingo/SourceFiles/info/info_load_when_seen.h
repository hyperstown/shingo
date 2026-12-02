// This file is part of Shingo, a native Signal client.
#pragma once

namespace Core {
class Service;
} // namespace Core

namespace Ui {
class RpWidget;
} // namespace Ui

namespace Info {

// Calls `load` when asked, once for a batch of events, and while `widget`
// is hidden or Shingo catches up only once that's over: what it loads,
// like a chat's media counts, goes through the whole chat, and catching
// up brings thousands of reasons to load it again.
[[nodiscard]] Fn<void()> LoadWhenSeen(
	not_null<Ui::RpWidget*> widget,
	not_null<Core::Service*> service,
	Fn<void()> load);

} // namespace Info
