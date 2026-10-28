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

namespace Info {
class Panel;
} // namespace Info

namespace Window {

class Notifications;

// Chat list on the left, the open conversation next to it and, when
// asked for, the chat's info in a third column. When the window is too
// narrow for three, the info covers the conversation.
class SessionWidget final : public Ui::RpWidget {
public:
	SessionWidget(
		QWidget *parent,
		not_null<Core::Service*> service,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox);
	~SessionWidget();

	[[nodiscard]] not_null<Data::Session*> session() const;
	[[nodiscard]] rpl::producer<> mainMenuRequests() const;
	[[nodiscard]] rpl::producer<int> unreadCountValue() const;
	void showConversation(const QString &id);

private:
	void toggleInfo();
	[[nodiscard]] bool infoFits() const;
	void updateGeometry();

	const std::unique_ptr<Data::Session> _session;
	not_null<Dialogs::Widget*> _dialogs;
	not_null<History::Widget*> _history;
	not_null<Info::Panel*> _info;
	not_null<Ui::RpWidget*> _separator;
	not_null<Ui::RpWidget*> _infoSeparator;
	bool _infoShown = false;
	std::unique_ptr<Notifications> _notifications;
	rpl::event_stream<> _mainMenuRequests;

};

} // namespace Window
