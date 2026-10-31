// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/timer.h"
#include "base/unique_qptr.h"
#include "calls/calls_group_call.h"
#include "ui/widgets/rp_window.h"

class Painter;

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class FlatLabel;
class PopupMenu;
class RoundButton;
} // namespace Ui

namespace Calls {

class Button;
class Devices;
class Media;

// The window of a group's call, like Telegram's: everyone's video or
// photo in a grid, and the controls at the bottom. While the call rings
// us it shows who calls, with Decline and Accept. Closing it while the
// call goes on only hides it.
class GroupPanel final : public Ui::RpWindow {
public:
	GroupPanel(
		not_null<Data::Session*> session,
		not_null<GroupCall*> call,
		not_null<Media*> media,
		not_null<Devices*> devices);
	~GroupPanel();

	void showAndActivate();

protected:
	void closeEvent(QCloseEvent *e) override;

private:
	struct Tile {
		uint32 demuxId = 0;
		QString id;
		bool video = false;
		bool muted = false;
		QRect rect;
	};

	void initControls();
	// The arrows on mute and camera, which choose the devices.
	void initDeviceToggles();
	void stateChanged(GroupCall::State state);
	void refreshTiles();
	void updateStatus();
	void updateControlsGeometry();
	void paint(Painter &p, QRect clip);
	void paintRinging(Painter &p);
	void paintTile(Painter &p, const Tile &tile);
	void paintPending(Painter &p);
	[[nodiscard]] QString statusText() const;
	[[nodiscard]] QString title() const;
	// The first of who waits to be let into a call link's call, for us,
	// its admin, to approve.
	[[nodiscard]] QString pendingId() const;
	[[nodiscard]] QRect pendingRect() const;

	const not_null<Data::Session*> _session;
	const not_null<GroupCall*> _call;
	const not_null<Media*> _media;
	const not_null<Devices*> _devices;
	const not_null<Ui::FlatLabel*> _title;
	const not_null<Ui::FlatLabel*> _status;
	const not_null<Button*> _screen;
	const not_null<Button*> _camera;
	const not_null<Button*> _decline;
	const not_null<Button*> _answerLeave;
	const not_null<Button*> _mute;
	const not_null<Ui::FlatLabel*> _pendingName;
	const not_null<Ui::RoundButton*> _approve;
	const not_null<Ui::RoundButton*> _deny;
	base::Timer _durationTimer;
	base::unique_qptr<Ui::PopupMenu> _devicesMenu;
	std::vector<Tile> _tiles;
	base::flat_map<uint32, QImage> _frames;
	QImage _ownFrame;
	int _buttonsTop = 0;

};

} // namespace Calls
