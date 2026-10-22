// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/rp_widget.h"

namespace Core {
class Service;
} // namespace Core

namespace Intro {

// Shows the QR code the phone scans to link this device.
class LinkWidget final : public Ui::RpWidget {
public:
	LinkWidget(QWidget *parent, not_null<Core::Service*> service);
	~LinkWidget();

private:
	void setupControls();
	void start();

	const not_null<Core::Service*> _service;
	rpl::event_stream<> _restarts;

};

} // namespace Intro
