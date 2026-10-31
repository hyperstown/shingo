// This file is part of Shingo, a native Signal client.
#pragma once

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Calls {

class Instance;

// Telegram's "Calls" from the side menu, Signal's Calls tab: making a call
// link, our call links and the newest calls, grouped like Telegram when the
// same person called the same way on the same day. A row opens its chat or
// its link, and its button calls back or joins.
void CallsBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	not_null<Instance*> calls,
	Fn<void(QString conversationId)> openChat);

} // namespace Calls
