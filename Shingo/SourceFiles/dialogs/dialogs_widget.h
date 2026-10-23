// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/rp_widget.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class CrossButton;
class FlatLabel;
class IconButton;
class InputField;
} // namespace Ui

namespace Dialogs {

class List;

// The left column: the menu button and the search field above the chat
// list, or the way back from the archive; and the connection state at
// the bottom while we're not online.
class Widget final : public Ui::RpWidget {
public:
	Widget(QWidget *parent, not_null<Data::Session*> session);

	void setActive(const QString &id);
	[[nodiscard]] rpl::producer<QString> chosen() const;
	// A message the search found: its chat and id.
	[[nodiscard]] auto messageChosen() const
		-> rpl::producer<std::pair<QString, int64>>;
	[[nodiscard]] rpl::producer<> mainMenuRequests() const;

protected:
	void keyPressEvent(QKeyEvent *e) override;

private:
	void setupHeader();
	void setupList();
	void setupConnectionState();
	void showArchive(bool shown);
	void clearSearch();
	void updateHeaderGeometry();
	void updateEmpty();

	const not_null<Data::Session*> _session;
	not_null<Ui::IconButton*> _menu;
	not_null<Ui::IconButton*> _back;
	not_null<Ui::FlatLabel*> _archiveTitle;
	not_null<Ui::InputField*> _search;
	not_null<Ui::CrossButton*> _cancelSearch;
	not_null<Ui::FlatLabel*> _empty;
	List *_list = nullptr;
	bool _archive = false;
	rpl::event_stream<> _mainMenuRequests;

};

} // namespace Dialogs
