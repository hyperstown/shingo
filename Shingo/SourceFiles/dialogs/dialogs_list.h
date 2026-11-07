// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "base/timer.h"
#include "base/unique_qptr.h"
#include "data/data_types.h"
#include "ui/effects/animations.h"
#include "ui/rp_widget.h"
#include "ui/text/text.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class BoxContent;
class PopupMenu;
} // namespace Ui

namespace Dialogs {

// The chats, newest first, with the archived ones behind a row of their
// own; or, while searching, the chats and contacts whose name matches
// and the messages that have the text. Searching in one chat finds only
// its messages, shown with who wrote them.
class List final : public Ui::RpWidget {
public:
	List(
		QWidget *parent,
		not_null<Data::Session*> session,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox);

	void setActive(const QString &id);
	void setQuery(const QString &query);
	void setArchive(bool shown);
	void setSearchInChat(const QString &id);

	// For the search field's arrow keys and Enter.
	void selectSkip(int direction);
	bool chooseSelected();
	// The part of the list to scroll into view: top and bottom.
	[[nodiscard]] rpl::producer<std::pair<int, int>> scrollToRequests() const;

	[[nodiscard]] rpl::producer<QString> chosen() const;
	// A message found by the search: its chat and id.
	[[nodiscard]] auto messageChosen() const
		-> rpl::producer<std::pair<QString, int64>>;
	[[nodiscard]] rpl::producer<> archiveRequests() const;
	// From a chat's menu.
	[[nodiscard]] rpl::producer<QString> openInWindowRequests() const;
	[[nodiscard]] rpl::producer<QString> chatDeleted() const;
	// Nothing to show, and no search still running.
	[[nodiscard]] bool empty() const;
	[[nodiscard]] rpl::producer<bool> emptyValue() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void contextMenuEvent(QContextMenuEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	enum class Kind {
		Chat,
		Archive,
		Header,
		Found,
	};
	struct Row {
		Kind kind = Kind::Chat;
		QString id;
		QString photo; // Whose userpic, the chat's when empty.
		int64 messageId = 0;
		bool group = false;
		bool self = false;
		Ui::Text::String name;
		QString author;
		QString media;
		Ui::Text::String preview;
		QString date;
		int unread = 0;
		bool muted = false;
		bool markedUnread = false;
		int pinned = 0;
		int top = 0;
	};

	void rebuild();
	void addChats();
	void addSearchResults();
	[[nodiscard]] Row chatRow(const Data::Conversation &conversation) const;
	[[nodiscard]] int rowHeight(const Row &row) const;
	void paintRow(Painter &p, const Row &row, bool over, bool active);
	void paintHeader(Painter &p, const Row &row);
	void updateOver(QPoint position);
	void setOver(int index);
	void choose(int index);
	[[nodiscard]] int rowAt(QPoint position) const;
	void updateRow(int index);
	void showChatMenu(const QString &id, QPoint globalPosition);
	[[nodiscard]] QString typingText(const Row &row) const;
	void typingChanged(const QString &id);

	const not_null<Data::Session*> _session;
	const Fn<void(object_ptr<Ui::BoxContent>)> _showBox;
	std::vector<Row> _rows;
	QString _active;
	QString _query;
	QString _searchInChat;
	int64 _activeMessage = 0;
	bool _archive = false;
	std::vector<Data::SearchResult> _found;
	bool _searching = false;
	base::Timer _searchTimer;
	rpl::variable<bool> _empty = true;
	int _over = -1;
	int _pressed = -1;
	rpl::event_stream<QString> _chosen;
	rpl::event_stream<std::pair<QString, int64>> _messageChosen;
	rpl::event_stream<> _archiveRequests;
	rpl::event_stream<QString> _openInWindowRequests;
	rpl::event_stream<QString> _chatDeleted;
	base::unique_qptr<Ui::PopupMenu> _menu;
	rpl::event_stream<std::pair<int, int>> _scrollToRequests;
	// Moves the typing dots of the chats where someone types.
	Ui::Animations::Basic _typingAnimation;

};

} // namespace Dialogs
