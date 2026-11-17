// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "ui/rp_widget.h"
#include "window/window_title.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class BoxContent;
} // namespace Ui

namespace History {
class Widget;
} // namespace History

namespace Info {
class Panel;
} // namespace Info

namespace Window {

// The open chat and, when asked for, its info: in a column next to it, or
// over it where there is no room for both.
class ChatColumns final : public Ui::RpWidget {
public:
	ChatColumns(
		QWidget *parent,
		not_null<Data::Session*> session,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox,
		bool infoShown);

	[[nodiscard]] not_null<History::Widget*> history() const;
	[[nodiscard]] const QString &conversationId() const;
	void showConversation(const QString &id);

	// "Message" on someone's profile in the info, or on a contact shared
	// in the chat.
	[[nodiscard]] rpl::producer<QString> chatRequests() const;
	// The info was opened or closed by hand.
	[[nodiscard]] rpl::producer<bool> infoShownChanges() const;
	// The window's buttons, in the headers at the window's sides.
	void setTitleControlsSpace(TitleControlsSpace space);

private:
	void toggleInfo();
	[[nodiscard]] bool infoFits() const;
	void updateGeometry();

	const not_null<History::Widget*> _history;
	const not_null<Info::Panel*> _info;
	bool _infoShown = false;
	TitleControlsSpace _titleControls;
	rpl::event_stream<bool> _infoShownChanges;

};

} // namespace Window
