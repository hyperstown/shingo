// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
} // namespace Ui

namespace History {

// Signal-Desktop's EditHistoryMessagesModal: what an edited message says
// now, then what it said before, each with when it was sent.
void EditHistoryBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const Data::Message &message);

} // namespace History
