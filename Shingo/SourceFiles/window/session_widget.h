// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/unique_qptr.h"
#include "ui/rp_widget.h"
#include "window/window_title.h"

namespace Calls {
class Call;
class Instance;
class TopBar;
} // namespace Calls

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

namespace Window {

class ChatColumns;
class ChatWindow;
class Notifications;

// Chat list on the left, the open conversation next to it and, when
// asked for, the chat's info in a third column. When the window is too
// narrow for three, the info covers the conversation. The list is flush
// with the window's edge and casts a shadow on the chat; the info floats
// on a card under the chat's header.
class SessionWidget final : public Ui::RpWidget {
public:
	SessionWidget(
		QWidget *parent,
		not_null<Core::Service*> service,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox);
	~SessionWidget();

	[[nodiscard]] not_null<Data::Session*> session() const;
	[[nodiscard]] not_null<Calls::Instance*> calls() const;
	[[nodiscard]] rpl::producer<> mainMenuRequests() const;
	[[nodiscard]] rpl::producer<int> unreadCountValue() const;
	void showConversation(const QString &id);
	void startCall(const QString &id, bool video);
	// The window's buttons, in the cards' headers at the window's sides.
	void setTitleControlsSpace(TitleControlsSpace space);

private:
	void updateGeometry();
	void refreshCallBar();
	void refreshGroupCallBar();
	void openInWindow(const QString &id);
	// The chat was deleted: it closes wherever it's open.
	void closeChat(const QString &id);
	// The chat the user looks at now, here or in a window of its own.
	[[nodiscard]] QString activeConversation() const;

	const std::unique_ptr<Data::Session> _session;
	not_null<Dialogs::Widget*> _dialogs;
	not_null<ChatColumns*> _chat;
	// The chat list casts it on the chat.
	not_null<Ui::RpWidget*> _dialogsShadow;
	std::vector<std::unique_ptr<ChatWindow>> _windows;
	std::unique_ptr<Notifications> _notifications;
	std::unique_ptr<Calls::Instance> _calls;
	base::unique_qptr<Calls::TopBar> _callBar;
	rpl::event_stream<> _mainMenuRequests;

};

} // namespace Window
