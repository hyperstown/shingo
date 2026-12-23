// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "data/data_types.h"
#include "ui/rp_widget.h"
#include "ui/widgets/shadow.h"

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
	// Next to the chat it floats on a round card with a shadow, which go
	// within its geometry; over the chat it fills its place.
	void setFloating(bool floating);
	// Over the chat where there's no room next to it, it's left with the
	// back arrow, like a page pushed on a phone, never a cross.
	void setCoversChat(bool covers);
	// The window's buttons in the header, at its right. Next to the chat
	// the panel then has no close button: the chat's header toggles it,
	// as an inspector is in a Mac app's toolbar.
	void setTitleControlsSkip(int skip);
	[[nodiscard]] QMargins shadowExtend() const;

	[[nodiscard]] rpl::producer<> closeRequests() const;
	// "Message" on someone's profile.
	[[nodiscard]] rpl::producer<QString> chatRequests() const;
	[[nodiscard]] rpl::producer<Data::MediaGallery> mediaOpenRequests() const;
	// Color on the open chat's profile.
	[[nodiscard]] rpl::producer<> chatColorRequests() const;
	[[nodiscard]] rpl::producer<> deleteChatRequests() const;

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
	[[nodiscard]] QRect card() const;
	[[nodiscard]] QRect inner() const;

	const not_null<Data::Session*> _session;
	const Fn<void(object_ptr<Ui::BoxContent>)> _showBox;
	QString _chatId;
	std::vector<Page> _stack;

	not_null<Ui::RpWidget*> _topBar;
	// Under the header when it's the chat's, over the chat.
	const not_null<Ui::RpWidget*> _topBarShadow;
	not_null<Ui::IconButton*> _back;
	not_null<Ui::IconButton*> _close;
	not_null<Ui::FlatLabel*> _title;
	not_null<Ui::ScrollArea*> _scroll;
	Ui::RpWidget *_content = nullptr;
	Ui::BoxShadow _shadow;
	bool _floating = false;
	bool _coversChat = false;
	int _titleControlsSkip = 0;

	rpl::event_stream<> _closeRequests;
	rpl::event_stream<QString> _chatRequests;
	rpl::event_stream<Data::MediaGallery> _mediaOpenRequests;
	rpl::event_stream<> _chatColorRequests;
	rpl::event_stream<> _deleteChatRequests;

};

} // namespace Info
