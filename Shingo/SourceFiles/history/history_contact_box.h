// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"

namespace Ui {
class GenericBox;
} // namespace Ui

namespace History {

// Signal-Desktop's ContactDetail: a shared contact's photo, then each of
// its numbers, emails and addresses to copy, and "Message" when they're
// on Signal.
void ContactBox(
	not_null<Ui::GenericBox*> box,
	const Data::SharedContact &contact,
	Fn<void()> message);

} // namespace History
