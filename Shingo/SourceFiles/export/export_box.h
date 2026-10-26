// This file is part of Shingo, a native Signal client.
#pragma once

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Export {

// Telegram's "Chat export settings": what to include, where and in which
// format. `started` is called once the export is on its way.
void SettingsBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const QString &conversationId,
	Fn<void()> started);

// The running export, and what it wrote once it's done. Closing it stops
// an export that isn't done.
void ProgressBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const QString &conversationId);

} // namespace Export
