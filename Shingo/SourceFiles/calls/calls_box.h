// This file is part of Shingo, a native Signal client.
#pragma once

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Calls {

// Telegram's "Calls" from the side menu, Signal's Calls tab: the newest
// calls, grouped like Telegram when the same person called the same way
// on the same day. A row opens its chat and its button calls back.
void CallsBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	Fn<void(QString conversationId)> openChat,
	Fn<void(QString conversationId, bool video)> call);

} // namespace Calls
