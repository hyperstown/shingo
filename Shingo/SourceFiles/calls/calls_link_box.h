// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class BoxContent;
class GenericBox;
} // namespace Ui

namespace Calls {

class Instance;

// A call link to share and join, like Telegram's call link box: the link
// to copy or send and, for its admin, its name and whether joining takes
// approval. `created` for a link just made, which nobody joined yet.
void CallLinkBox(
	not_null<Ui::GenericBox*> box,
	not_null<Data::Session*> session,
	not_null<Instance*> calls,
	Data::CallLink link,
	bool created);

// Someone's link: what the call is and joining it, like Telegram's
// ConferenceCallJoinConfirm.
void JoinCallLinkBox(
	not_null<Ui::GenericBox*> box,
	not_null<Instance*> calls,
	Data::CallLink link);

// A signal.link/call URL: asks the call server about the link, then
// shows it or why it can't be joined.
void OpenCallLink(
	not_null<Data::Session*> session,
	not_null<Instance*> calls,
	const QString &url,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox,
	Fn<void(QString)> showToast);

} // namespace Calls
