// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/timer.h"
#include "ui/rp_widget.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class AbstractButton;
class FlatLabel;
class IconButton;
} // namespace Ui

namespace Calls {

class Call;

// The bar over the chats while a call goes on, like Telegram's: mute, how
// long it's been, who it's with and hanging up. Clicking it shows the
// call's window again.
class TopBar final : public Ui::RpWidget {
public:
	TopBar(
		QWidget *parent,
		not_null<Data::Session*> session,
		not_null<Call*> call);

	[[nodiscard]] rpl::producer<> panelRequests() const;

private:
	void updateDuration();
	void updateControlsGeometry();

	const not_null<Call*> _call;
	const not_null<Ui::IconButton*> _mute;
	const not_null<Ui::FlatLabel*> _duration;
	const not_null<Ui::AbstractButton*> _info;
	const not_null<Ui::FlatLabel*> _name;
	const not_null<Ui::IconButton*> _hangup;
	base::Timer _durationTimer;

};

} // namespace Calls
