// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/rp_widget.h"

namespace Data {
class Session;
} // namespace Data

namespace Dialogs {

class List;

// The left column: a header with the connection state above the chat list.
class Widget final : public Ui::RpWidget {
public:
	Widget(QWidget *parent, not_null<Data::Session*> session);

	void setActive(const QString &id);
	[[nodiscard]] rpl::producer<QString> chosen() const;
	[[nodiscard]] rpl::producer<> mainMenuRequests() const;

private:
	void setupHeader();
	void setupList();

	const not_null<Data::Session*> _session;
	List *_list = nullptr;
	rpl::event_stream<> _mainMenuRequests;

};

} // namespace Dialogs
