// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/layers/layer_widget.h"
#include "ui/text/text.h"

namespace Core {
class Service;
} // namespace Core

namespace Ui {
class SettingsButton;
} // namespace Ui

namespace Window {

// The panel that slides in from the left, like Telegram's main menu.
class MainMenu final : public Ui::LayerWidget {
public:
	MainMenu(
		QWidget *parent,
		not_null<Core::Service*> service,
		Fn<void()> showSettings);

	void parentResized() override;

protected:
	void paintEvent(QPaintEvent *e) override;

private:
	void setupSettings();
	void setupNightMode();
	void setupFooter();
	void refreshName();
	[[nodiscard]] QRect userpicRect() const;

	const not_null<Core::Service*> _service;
	const Fn<void()> _showSettings;
	Ui::Text::String _name;
	Ui::SettingsButton *_settings = nullptr;
	Ui::SettingsButton *_nightMode = nullptr;

};

} // namespace Window
