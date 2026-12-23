// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/rp_widget.h"

namespace Core {
class Service;
} // namespace Core

namespace Ui {
class GenericBox;
} // namespace Ui

namespace Intro {

// Shows the QR code the phone scans to link this device.
class LinkWidget final : public Ui::RpWidget {
public:
	LinkWidget(QWidget *parent, not_null<Core::Service*> service);
	~LinkWidget();

	void setTitleControlsSkip(int skip);

private:
	void setupControls();
	// To what's here, when the device is linked again.
	void setupBack();
	void start();

	const not_null<Core::Service*> _service;
	rpl::variable<int> _titleControlsSkip = 0;
	rpl::event_stream<> _restarts;

};

// Asks what becomes of the chats here, then shows the code, like
// Signal-Desktop's MaybeTransferModal.
void RelinkBox(
	not_null<Ui::GenericBox*> box,
	not_null<Core::Service*> service);

} // namespace Intro
