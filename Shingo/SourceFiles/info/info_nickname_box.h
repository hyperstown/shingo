// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "data/data_types.h"

namespace Core {
class Service;
} // namespace Core

namespace Ui {
class BoxContent;
class GenericBox;
} // namespace Ui

namespace Info {

// Signal's nickname and note for a contact, which only we see. Mirrors
// Signal-Desktop's EditNicknameAndNoteModal.
void NicknameBox(
	not_null<Ui::GenericBox*> box,
	not_null<Core::Service*> service,
	const Data::ConversationInfo &info,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox);

} // namespace Info
