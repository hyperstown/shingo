// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/timer.h"

class QMenu;
class QSystemTrayIcon;

namespace Window {

// The tray icon with the unread count, which shows and hides the window.
// The count also goes to the taskbar entry, through the Unity launcher API
// Plasma's task manager understands.
class Tray final {
public:
	Tray(not_null<QWidget*> window, Fn<void()> quit);
	~Tray();

	[[nodiscard]] bool available() const;
	void setUnreadCount(int count);

private:
	void refreshIcon();
	void toggleWindow();
	void updateLauncherCount();

	const not_null<QWidget*> _window;
	std::unique_ptr<QSystemTrayIcon> _icon;
	std::unique_ptr<QMenu> _menu;
	base::Timer _launcherRetry;
	int _unreadCount = 0;

};

// Brings the window to the front.
void Activate(not_null<QWidget*> window);

} // namespace Window
