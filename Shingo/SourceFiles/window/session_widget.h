// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/rp_widget.h"

namespace Core {
class Service;
} // namespace Core

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class BoxContent;
} // namespace Ui

namespace Dialogs {
class Widget;
} // namespace Dialogs

namespace History {
class Widget;
} // namespace History

namespace Window {

class Notifications;

// Chat list on the left, the open conversation on the right.
class SessionWidget final : public Ui::RpWidget {
public:
	SessionWidget(
		QWidget *parent,
		not_null<Core::Service*> service,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox);
	~SessionWidget();

	[[nodiscard]] rpl::producer<> mainMenuRequests() const;
	[[nodiscard]] rpl::producer<int> unreadCountValue() const;
	void showConversation(const QString &id);

private:
	const std::unique_ptr<Data::Session> _session;
	not_null<Dialogs::Widget*> _dialogs;
	not_null<History::Widget*> _history;
	std::unique_ptr<Notifications> _notifications;
	rpl::event_stream<> _mainMenuRequests;

};

} // namespace Window
