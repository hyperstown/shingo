// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "ui/rp_widget.h"

namespace Core {
class Service;
} // namespace Core

namespace Ui {
class BoxContent;
} // namespace Ui

namespace Intro {

// Shows the phone's message history coming in after linking, like
// Signal-Desktop's InstallScreenBackupImportStep.
class TransferWidget final : public Ui::RpWidget {
public:
	TransferWidget(
		QWidget *parent,
		not_null<Core::Service*> service,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox);

private:
	void setupControls();
	void confirmCancel();
	void cancel();

	const not_null<Core::Service*> _service;
	const Fn<void(object_ptr<Ui::BoxContent>)> _showBox;
	rpl::variable<bool> _canceling = false;

};

} // namespace Intro
