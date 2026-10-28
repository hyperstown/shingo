// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"

namespace Core {
class Service;
} // namespace Core

namespace Ui {
class BoxContent;
class GenericBox;
} // namespace Ui

namespace Info {

// Telegram's "My Profile": our picture, name, number, username and
// About line, with a way to change the name and the About line.
void MyProfileBox(
	not_null<Ui::GenericBox*> box,
	not_null<Core::Service*> service,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox);

// Our name and About line, which change on every device.
void EditProfileBox(
	not_null<Ui::GenericBox*> box,
	not_null<Core::Service*> service);

} // namespace Info
