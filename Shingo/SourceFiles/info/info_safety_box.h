// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class BoxContent;
class GenericBox;
} // namespace Ui

namespace Info {

// The safety number with a contact, to compare with their phone, and
// marking it verified.
void SafetyNumberBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const QString &conversationId);

// Asked before sending to a chat where safety numbers changed, or when
// that holds up something sent there. `send` goes ahead once the user
// agrees; otherwise what waits there isn't sent.
void SafetyChangedBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const QString &conversationId,
	Fn<void()> send,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox);

} // namespace Info
