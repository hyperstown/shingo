// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/timer.h"
#include "data/data_types.h"
#include "ui/rp_widget.h"
#include "ui/text/text.h"

namespace Data {
class Session;
} // namespace Data

namespace Dialogs {

// The chats, newest first, with the archived ones behind a row of their
// own; or, while searching, the chats and contacts whose name matches
// and the messages that have the text.
class List final : public Ui::RpWidget {
public:
	List(QWidget *parent, not_null<Data::Session*> session);

	void setActive(const QString &id);
	void setQuery(const QString &query);
	void setArchive(bool shown);

	[[nodiscard]] rpl::producer<QString> chosen() const;
	// A message found by the search: its chat and id.
	[[nodiscard]] auto messageChosen() const
		-> rpl::producer<std::pair<QString, int64>>;
	[[nodiscard]] rpl::producer<> archiveRequests() const;
	[[nodiscard]] bool empty() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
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
	[[nodiscard]] int rowAt(QPoint position) const;
	void updateRow(int index);

	const not_null<Data::Session*> _session;
	std::vector<Row> _rows;
	QString _active;
	QString _query;
	bool _archive = false;
	std::vector<Data::SearchResult> _found;
	base::Timer _searchTimer;
	int _over = -1;
	int _pressed = -1;
	rpl::event_stream<QString> _chosen;
	rpl::event_stream<std::pair<QString, int64>> _messageChosen;
	rpl::event_stream<> _archiveRequests;

};

} // namespace Dialogs
