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
class GroupCall;

// The bar over the chats while a call goes on, like Telegram's: mute, how
// long it's been, who it's with and hanging up. Clicking it shows the
// call's window again.
class TopBar final : public Ui::RpWidget {
public:
	TopBar(
		QWidget *parent,
		not_null<Data::Session*> session,
		not_null<Call*> call);
	TopBar(
		QWidget *parent,
		not_null<Data::Session*> session,
		not_null<GroupCall*> call);

	[[nodiscard]] rpl::producer<> panelRequests() const;

private:
	// What the bar shows of either kind of call.
	struct Source {
		QString peerId;
		bool group = false;
		// A call link's call has no chat to name it: empty for others.
		Fn<QString()> title;
		rpl::producer<> titleChanges;
		Fn<bool()> muted;
		rpl::producer<bool> mutedValue;
		Fn<void(bool)> setMuted;
		Fn<void()> hangup;
		// When it started going on, 0 before.
		Fn<crl::time()> startedAt;
		// Changes that may start or stop the duration.
		rpl::producer<> stateChanges;
	};

	TopBar(
		QWidget *parent,
		not_null<Data::Session*> session,
		Source source);

	void updateDuration();
	void updateControlsGeometry();
	void paint(QPainter &p, QRect clip);

	Source _source;
	const not_null<Ui::IconButton*> _mute;
	const not_null<Ui::FlatLabel*> _duration;
	const not_null<Ui::AbstractButton*> _info;
	const not_null<Ui::FlatLabel*> _name;
	const not_null<Ui::IconButton*> _hangup;
	base::Timer _durationTimer;

};

} // namespace Calls
