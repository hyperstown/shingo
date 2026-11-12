// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "data/data_types.h"
#include "ui/rp_widget.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class BoxContent;
class FlatLabel;
class IconButton;
class ScrollArea;
} // namespace Ui

namespace Info {

// The column with a chat's details, like Telegram's third column: its
// profile, and the profiles and media lists opened from there, with a
// back button to return.
class Panel final : public Ui::RpWidget {
public:
	Panel(
		QWidget *parent,
		not_null<Data::Session*> session,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox);

	// Starts over with the profile of the chat that is open.
	void showConversation(const QString &id);
	// Someone's profile on top of what is shown, like from a member list.
	void showProfile(const QString &id);

	[[nodiscard]] rpl::producer<> closeRequests() const;
	// "Message" on someone's profile.
	[[nodiscard]] rpl::producer<QString> chatRequests() const;
	[[nodiscard]] rpl::producer<Data::MediaGallery> mediaOpenRequests() const;
	// Color on the open chat's profile.
	[[nodiscard]] rpl::producer<> chatColorRequests() const;

protected:
	void paintEvent(QPaintEvent *e) override;

private:
	struct Page {
		QString conversationId;
		std::optional<Data::MediaKind> media;
		bool commonGroups = false;
	};

	void push(Page page);
	void back();
	void showPage();
	void updateGeometry();

	const not_null<Data::Session*> _session;
	const Fn<void(object_ptr<Ui::BoxContent>)> _showBox;
	QString _chatId;
	std::vector<Page> _stack;

	not_null<Ui::RpWidget*> _topBar;
	not_null<Ui::IconButton*> _back;
	not_null<Ui::IconButton*> _close;
	not_null<Ui::FlatLabel*> _title;
	not_null<Ui::ScrollArea*> _scroll;
	Ui::RpWidget *_content = nullptr;

	rpl::event_stream<> _closeRequests;
	rpl::event_stream<QString> _chatRequests;
	rpl::event_stream<Data::MediaGallery> _mediaOpenRequests;
	rpl::event_stream<> _chatColorRequests;

};

} // namespace Info
