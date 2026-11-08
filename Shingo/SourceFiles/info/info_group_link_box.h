// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Info {

// Signal-Desktop's GroupLinkManagement: the group link on or off, with
// or without the admins' approval, to copy or replace. Members who aren't
// admins only copy it.
void GroupLinkBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const QString &id,
	const Data::ConversationInfo &info);

// Signal-Desktop's join prompt for a signal.group link: what the group
// is, then joining it or asking to.
void JoinGroupBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	const QString &url,
	Fn<void(QString)> openChat);

} // namespace Info
