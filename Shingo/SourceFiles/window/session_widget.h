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

namespace Window {

// Chat list on the left, the open conversation on the right.
class SessionWidget final : public Ui::RpWidget {
public:
	SessionWidget(
		QWidget *parent,
		not_null<Core::Service*> service,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox);
	~SessionWidget();

	[[nodiscard]] rpl::producer<> mainMenuRequests() const;

private:
	const std::unique_ptr<Data::Session> _session;
	rpl::event_stream<> _mainMenuRequests;

};

} // namespace Window
