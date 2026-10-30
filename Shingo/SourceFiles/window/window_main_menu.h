// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/layers/layer_widget.h"
#include "ui/text/text.h"

namespace Core {
class Service;
} // namespace Core

namespace Ui {
class BoxContent;
class SettingsButton;
class VerticalLayout;
} // namespace Ui

namespace Window {

// What the main menu's items open.
struct MainMenuActions {
	Fn<void()> profile;
	Fn<void()> newGroup;
	Fn<void()> contacts;
	Fn<void()> calls;
	Fn<void()> savedMessages;
	Fn<void()> settings;
	Fn<void(object_ptr<Ui::BoxContent>)> showBox;
};

// The panel that slides in from the left, like Telegram's main menu,
// without what Signal doesn't have: channels and emoji statuses.
class MainMenu final : public Ui::LayerWidget {
public:
	MainMenu(
		QWidget *parent,
		not_null<Core::Service*> service,
		MainMenuActions actions);

	void parentResized() override;

protected:
	void paintEvent(QPaintEvent *e) override;

private:
	void setupMenu();
	void setupNightMode();
	void setupFooter();
	void refreshName();
	[[nodiscard]] QRect userpicRect() const;
	[[nodiscard]] not_null<Ui::SettingsButton*> addButton(
		const QString &text,
		const style::icon &icon,
		Fn<void()> callback);

	const not_null<Core::Service*> _service;
	const MainMenuActions _actions;
	rpl::event_stream<bool> _nightModeSwitches;
	Ui::Text::String _name;
	QImage _userpic;
	not_null<Ui::VerticalLayout*> _menu;

};

} // namespace Window
