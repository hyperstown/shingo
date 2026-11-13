// This file is part of Shingo, a native Signal client.
#include "window/window_main_menu.h"

#include "core/core_service.h"
#include "core/flavor.h"
#include "window/window_theme.h"
#include "base/call_delayed.h"
#include "ui/button_icon.h"
#include "ui/layers/generic_box.h"
#include "ui/pill_button.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/shadow.h"
#include "ui/wrap/vertical_layout.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/userpic.h"
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

namespace Window {

MainMenu::MainMenu(
	QWidget *parent,
	not_null<Core::Service*> service,
	MainMenuActions actions)
: LayerWidget(parent)
, _service(service)
, _actions(std::move(actions))
, _menu(Ui::CreateChild<Ui::VerticalLayout>(this)) {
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

	setupMenu();
	setupFooter();
}

not_null<Ui::SettingsButton*> MainMenu::addButton(
		const QString &text,
		const style::icon &icon,
		Fn<void()> callback) {
	const auto button = _menu->add(object_ptr<Ui::PillButton>(
		_menu,
		rpl::single(text),
		st::mainMenuButton));
	Ui::AddButtonIcon(button, icon);
	if (callback) {
		button->setClickedCallback(std::move(callback));
	}
	return button;
}

void MainMenu::setupMenu() {
	_menu->add(object_ptr<Ui::PlainShadow>(_menu));
	addButton(u"My Profile"_q, st::mainMenuProfileIcon, _actions.profile);
	_menu->add(
		object_ptr<Ui::PlainShadow>(_menu),
		style::margins(0, st::mainMenuSkip, 0, st::mainMenuSkip));
	addButton(u"New Group"_q, st::mainMenuGroupsIcon, _actions.newGroup);
	addButton(u"Contacts"_q, st::mainMenuContactsIcon, _actions.contacts);
	addButton(u"Calls"_q, st::mainMenuCallsIcon, _actions.calls);
	addButton(
		u"Saved Messages"_q,
		st::mainMenuSavedIcon,
		_actions.savedMessages);
	addButton(u"Settings"_q, st::mainMenuSettingsIcon, _actions.settings);
	setupNightMode();

	widthValue(
	) | rpl::on_next([=](int width) {
		_menu->resizeToWidth(width);
		_menu->moveToLeft(0, st::mainMenuCoverHeight);
	}, _menu->lifetime());
}

void MainMenu::refreshName() {
	const auto &profile = _service->selfProfile();
	_name.setText(
		st::semiboldTextStyle,
		profile.name.isEmpty()
			? _service->account().number
			: profile.name);
	_userpic = profile.avatar.isNull()
		? QImage()
		: Ui::PrepareUserpic(profile.avatar, st::mainMenuUserpicSize);
}

QRect MainMenu::userpicRect() const {
	return QRect(
		st::mainMenuUserpicLeft,
		st::mainMenuUserpicTop,
		st::mainMenuUserpicSize,
		st::mainMenuUserpicSize);
}

void MainMenu::setupNightMode() {
	const auto button = addButton(
		u"Night Mode"_q,
		st::mainMenuNightIcon,
		nullptr);
	button->toggleOn(rpl::merge(
		Theme::IsNightModeValue(),
		_nightModeSwitches.events()));

	// Switching the palette mid-animation would make the toggle jump, so
	// the theme follows once the toggle has finished moving.
	const auto weak = QPointer<MainMenu>(this);
	const auto apply = [=](bool night) {
		if (weak) {
			base::call_delayed(
				st::mainMenuButton.toggle.duration,
				this,
				[=] { Theme::SetNightMode(night); });
		} else {
			Theme::SetNightMode(night);
		}
	};
	button->toggledChanges(
	) | rpl::filter([=](bool night) {
		return (night != Theme::IsNightMode());
	}) | rpl::on_next([=](bool night) {
		if (!Theme::AutoNightMode()) {
			apply(night);
			return;
		}
		// Like Telegram's ToggleNightModeWithConfirmation.
		_actions.showBox(Box([=](not_null<Ui::GenericBox*> box) {
			const auto disabled = std::make_shared<bool>(false);
			box->addRow(object_ptr<Ui::FlatLabel>(
				box,
				u"You have night mode matching the system's dark mode. "
				"If you want to switch it yourself, you'll need to turn "
				"that off first."_q,
				st::boxLabel));
			box->addButton(rpl::single(u"Turn off"_q), [=] {
				*disabled = true;
				Theme::SetAutoNightMode(false);
				box->closeBox();
				apply(night);
			});
			box->addButton(rpl::single(u"Cancel"_q), [=] {
				box->closeBox();
			});
			box->boxClosing(
			) | rpl::on_next([=] {
				if (!*disabled && weak) {
					_nightModeSwitches.fire(Theme::IsNightMode());
				}
			}, box->lifetime());
		}));
	}, button->lifetime());
}

void MainMenu::setupFooter() {
	const auto app = Ui::CreateChild<Ui::FlatLabel>(
		this,
		Core::AppName(),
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

	Ui::PaintUserpic(
		p,
		userpicRect(),
		_userpic,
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

	// Where Telegram has the emoji status: Signal has none.
	if (!_service->selfProfile().name.isEmpty()) {
		p.setFont(st::normalFont);
		p.setPen(st::windowSubTextFg);
		p.drawTextLeft(
			st::mainMenuCoverNameLeft,
			st::mainMenuCoverStatusTop,
			width(),
			st::normalFont->elided(_service->account().number, available));
	}
}

} // namespace Window
