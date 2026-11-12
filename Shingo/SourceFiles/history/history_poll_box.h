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

// Signal-Desktop's PollCreateModal: a question and 2 to 10 options, a new
// option field showing as the last one is filled.
void PollCreateBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const QString &conversationId);

// Signal-Desktop's PollVotesModal: who chose each option.
void PollVotesBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const Data::Message &message);

} // namespace History
