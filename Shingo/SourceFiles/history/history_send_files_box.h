// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_text.h"
#include "data/data_types.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
} // namespace Ui

namespace History {

// Files about to be sent, pasted, dropped or chosen, to confirm first:
// photos as a preview, other files as they show in the chat, and the
// composer's text that goes along as their caption. Enter sends.
void SendFilesBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	std::vector<Data::OutgoingFile> files,
	Data::FormattedText caption,
	Fn<void()> send);

} // namespace History
