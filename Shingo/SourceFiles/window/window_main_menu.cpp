// This file is part of Shingo, a native Signal client.
#include "window/window_main_menu.h"

#include "core/core_service.h"
#include "window/window_theme.h"
#include "base/call_delayed.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/userpic.h"
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

namespace Window {
namespace {

void AddIcon(not_null<Ui::SettingsButton*> button, const style::icon &icon) {
	const auto widget = Ui::CreateChild<Ui::RpWidget>(button.get());
	widget->setAttribute(Qt::WA_TransparentForMouseEvents);
	widget->resize(icon.size());
	widget->paintRequest(
	) | rpl::on_next([=, &icon] {
		auto p = QPainter(widget);
		icon.paint(p, 0, 0, widget->width());
	}, widget->lifetime());
	button->heightValue(
	) | rpl::on_next([=](int height) {
		widget->moveToLeft(
			button->st().iconLeft,
			(height - widget->height()) / 2);
	}, widget->lifetime());
}

} // namespace

MainMenu::MainMenu(
	QWidget *parent,
	not_null<Core::Service*> service,
	Fn<void()> showSettings)
: LayerWidget(parent)
, _service(service)
, _showSettings(std::move(showSettings)) {
	refreshName();
	_service->selfProfileChanges(
	) | rpl::on_next([=] {
		refreshName();
		update();
	}, lifetime());

	style::PaletteChanged(
	) | rpl::on_next([=] {
		update();
	}, lifetime());

	setupSettings();
	setupNightMode();
	setupFooter();
}

void MainMenu::setupSettings() {
	_settings = Ui::CreateChild<Ui::SettingsButton>(
		this,
		rpl::single(u"Settings"_q),
		st::mainMenuButton);
	AddIcon(_settings, st::mainMenuSettingsIcon);
	_settings->setClickedCallback([=] {
		_showSettings();
	});
	widthValue(
	) | rpl::on_next([=](int width) {
		_settings->resizeToWidth(width);
		_settings->moveToLeft(0, st::mainMenuCoverHeight + st::mainMenuSkip);
	}, _settings->lifetime());
}

void MainMenu::refreshName() {
	const auto &profile = _service->selfProfile();
	_name.setText(
		st::semiboldTextStyle,
		profile.name.isEmpty()
			? _service->account().number
			: profile.name);
}

QRect MainMenu::userpicRect() const {
	return QRect(
		st::mainMenuUserpicLeft,
		st::mainMenuUserpicTop,
		st::mainMenuUserpicSize,
		st::mainMenuUserpicSize);
}

void MainMenu::setupNightMode() {
	_nightMode = Ui::CreateChild<Ui::SettingsButton>(
		this,
		rpl::single(u"Night Mode"_q),
		st::mainMenuButton);
	AddIcon(_nightMode, st::mainMenuNightIcon);
	_nightMode->toggleOn(Theme::IsNightModeValue());

	// Switching the palette mid-animation would make the toggle jump, so
	// the theme follows once the toggle has finished moving.
	_nightMode->toggledChanges(
	) | rpl::filter([=](bool night) {
		return (night != Theme::IsNightMode());
	}) | rpl::on_next([=](bool night) {
		base::call_delayed(
			st::mainMenuButton.toggle.duration,
			this,
			[=] { Theme::SetNightMode(night); });
	}, _nightMode->lifetime());

	widthValue(
	) | rpl::on_next([=](int width) {
		_nightMode->resizeToWidth(width);
		_nightMode->moveToLeft(
			0,
			st::mainMenuCoverHeight + st::mainMenuSkip + _settings->height());
	}, _nightMode->lifetime());
}

void MainMenu::setupFooter() {
	const auto app = Ui::CreateChild<Ui::FlatLabel>(
		this,
		u"Shingo"_q,
		st::mainMenuAppLabel);
	const auto version = Ui::CreateChild<Ui::FlatLabel>(
		this,
		u"Version "_q + QCoreApplication::applicationVersion(),
		st::mainMenuVersionLabel);
	heightValue(
	) | rpl::on_next([=](int height) {
		app->moveToLeft(
			st::mainMenuFooterLeft,
			height - st::mainMenuAppBottom - app->height());
		version->moveToLeft(
			st::mainMenuFooterLeft,
			height - st::mainMenuVersionBottom - version->height());
	}, lifetime());
}

void MainMenu::parentResized() {
	resize(st::mainMenuWidth, parentWidget()->height());
}

void MainMenu::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto clip = e->rect();
	p.fillRect(clip, st::mainMenuBg);

	const auto &profile = _service->selfProfile();
	Ui::PaintUserpic(
		p,
		userpicRect(),
		profile.avatar,
		_service->account().aci,
		_name.toString());

	const auto available = width()
		- st::mainMenuCoverNameLeft
		- st::mainMenuCoverRight;
	p.setPen(st::windowBoldFg);
	_name.drawLeftElided(
		p,
		st::mainMenuCoverNameLeft,
		st::mainMenuCoverNameTop,
		available,
		width());

	if (!profile.name.isEmpty()) {
		p.setFont(st::normalFont);
		p.setPen(st::windowSubTextFg);
		p.drawTextLeft(
			st::mainMenuCoverNameLeft,
			st::mainMenuCoverStatusTop,
			width(),
			st::normalFont->elided(profile.number, available));
	}
	p.fillRect(
		0,
		st::mainMenuCoverHeight - st::lineWidth,
		width(),
		st::lineWidth,
		st::shadowFg);
}

} // namespace Window
