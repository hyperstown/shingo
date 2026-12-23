// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "base/unique_qptr.h"
#include "ui/rp_widget.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class BoxContent;
class CrossButton;
class FlatLabel;
class IconButton;
class InputField;
class ScrollArea;
} // namespace Ui

namespace Dialogs {

class List;
class Notice;

// The left column: the menu button and the search field above the chat
// list, or the way back from the archive; and the connection state at
// the bottom while we're not online. A search can be limited to one
// chat, which then shows under the field like in Telegram.
class Widget final : public Ui::RpWidget {
public:
	Widget(
		QWidget *parent,
		not_null<Data::Session*> session,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox);
	~Widget();

	// The window's buttons in the header, before the menu button.
	void setTitleControlsSkip(int skip);
	void setActive(const QString &id);
	void focusSearch();
	void searchInChat(const QString &id);
	void cancelSearchInChat();
	// The chat the search is limited to, empty for none.
	[[nodiscard]] rpl::producer<QString> searchInChatValue() const;
	[[nodiscard]] const QString &searchInChatId() const;
	[[nodiscard]] rpl::producer<QString> chosen() const;
	// A message the search found: its chat and id.
	[[nodiscard]] auto messageChosen() const
		-> rpl::producer<std::pair<QString, int64>>;
	[[nodiscard]] rpl::producer<> mainMenuRequests() const;
	// From a chat's menu.
	[[nodiscard]] rpl::producer<QString> openInWindowRequests() const;
	[[nodiscard]] rpl::producer<QString> chatDeleted() const;

protected:
	void keyPressEvent(QKeyEvent *e) override;

private:
	void setupHeader();
	void setupSearchIn();
	void setupList();
	void setupConnectionState();
	void setupNotice();
	void showArchive(bool shown);
	// The cross and Escape take the text away first, then the chat.
	void cancelSearchStep();
	void clearSearch();
	void updateCancelSearch();
	void updateHeaderGeometry();
	void updateListGeometry();
	void updateEmpty();

	const not_null<Data::Session*> _session;
	const Fn<void(object_ptr<Ui::BoxContent>)> _showBox;
	not_null<Ui::IconButton*> _menu;
	not_null<Ui::IconButton*> _back;
	not_null<Ui::FlatLabel*> _archiveTitle;
	not_null<Ui::InputField*> _search;
	not_null<Ui::CrossButton*> _cancelSearch;
	not_null<Ui::FlatLabel*> _empty;
	not_null<Ui::RpWidget*> _searchIn;
	Ui::ScrollArea *_scroll = nullptr;
	List *_list = nullptr;
	base::unique_qptr<Notice> _notice;
	bool _archive = false;
	int _titleControlsSkip = 0;
	rpl::variable<QString> _searchInChat;
	rpl::event_stream<> _mainMenuRequests;
	rpl::event_stream<QString> _openInWindowRequests;
	rpl::event_stream<QString> _chatDeleted;

};

} // namespace Dialogs
