// This file is part of Shingo, a native Signal client.
#pragma once

namespace Core {
class Service;
} // namespace Core

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Info {

// Telegram's "My Profile": our picture, which changes from its camera,
// our name and About line to edit right there, our number and username.
// From Settings it's their My Account, with back to them.
void MyProfileBox(
	not_null<Ui::GenericBox*> box,
	not_null<Core::Service*> service,
	bool fromSettings);

} // namespace Info
