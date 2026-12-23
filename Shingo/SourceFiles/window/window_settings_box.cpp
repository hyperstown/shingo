// This file is part of Shingo, a native Signal client.
#include "window/window_settings_box.h"

#include "calls/calls_devices.h"
#include "chat_helpers/dictionaries_box.h"
#include "chat_helpers/spelling.h"
#include "core/core_service.h"
#include "core/sandbox.h"
#include "core/settings.h"
#include "ui/button_icon.h"
#include "ui/layers/generic_box.h"
#include "ui/painter.h"
#include "ui/pill_button.h"
#include "ui/qt_object_factory.h"
#include "ui/userpic.h"
#include "ui/widgets/box_content_divider.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/checkbox.h"
#include "ui/widgets/labels.h"
#include "ui/wrap/slide_wrap.h"
#include "window/window_appearance.h"
#include "window/window_chat_theme.h"
#include "window/window_theme.h"
#include "ui/style/style_core_scale.h"

#include "styles/style_layers.h"
#include "styles/style_window.h"

namespace Window {
namespace {

constexpr auto kCooldownOptions = { 30, 60, 120, 300, 600 };

[[nodiscard]] QString CooldownText(int seconds) {
	if (seconds < 60) {
		return u"%1 seconds"_q.arg(seconds);
	}
	const auto minutes = seconds / 60;
	return (minutes == 1) ? u"1 minute"_q : u"%1 minutes"_q.arg(minutes);
}

// A value at the right of a button, like Telegram's settings show, cut
// short to fit half of it.
void AddRightLabel(
		not_null<Ui::SettingsButton*> button,
		const style::SettingsButton &st,
		rpl::producer<QString> text) {
	const auto label = Ui::CreateChild<Ui::FlatLabel>(
		button.get(),
		st.rightLabel);
	label->setAttribute(Qt::WA_TransparentForMouseEvents);
	label->show();
	rpl::combine(
		button->widthValue(),
		std::move(text)
	) | rpl::on_next([=, &st](int width, const QString &text) {
		const auto &font = st.rightLabel.style.font;
		label->setText(font->elided(text, width / 2));
		label->resizeToWidth(label->textMaxWidth());
		label->moveToRight(st.padding.right(), st.padding.top(), width);
	}, label->lifetime());
}

// Telegram's ChooseMediaDeviceBox: the devices as radio buttons, the
// system's default first.
void ChooseDeviceBox(
		not_null<Ui::GenericBox*> box,
		const QString &title,
		std::vector<QString> names,
		int chosen,
		Fn<void(int index)> choose) {
	box->setTitle(rpl::single(title));
	box->setWidth(st::boxWideWidth);
	if (names.empty()) {
		box->addRow(
			object_ptr<Ui::FlatLabel>(
				box,
				u"No devices available."_q,
				st::boxLabel),
			st::settingsCooldownAboutPadding);
	}
	const auto group = std::make_shared<Ui::RadiobuttonGroup>(chosen);
	for (auto i = 0; i != int(names.size()); ++i) {
		box->addRow(
			object_ptr<Ui::Radiobutton>(
				box,
				group,
				i,
				names[i],
				st::defaultBoxCheckbox),
			st::settingsCooldownOptionPadding);
	}
	group->setChangedCallback([=](int index) {
		choose(index);
		box->closeBox();
	});
	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

void CooldownBox(not_null<Ui::GenericBox*> box) {
	box->setTitle(rpl::single(u"Notification cooldown"_q));
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"When a chat gets many messages, only the first one "
				"notifies you. The rest stay quiet for this long, or until "
				"you read the chat. Mentions and replies to you always "
				"notify."_q,
			st::boxLabel),
		st::settingsCooldownAboutPadding);
	const auto group = std::make_shared<Ui::RadiobuttonGroup>(
		Core::NotificationCooldownTimeSetting());
	for (const auto seconds : kCooldownOptions) {
		box->addRow(
			object_ptr<Ui::Radiobutton>(
				box,
				group,
				seconds,
				CooldownText(seconds),
				st::defaultBoxCheckbox),
			st::settingsCooldownOptionPadding);
	}
	group->setChangedCallback([=](int seconds) {
		Core::SetNotificationCooldownTimeSetting(seconds);
		box->closeBox();
	});
	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

// Sections after the first come under a divider, like Telegram's.
void AddSection(
		not_null<Ui::GenericBox*> box,
		const QString &title,
		bool first = false) {
	if (!first) {
		box->addSkip(st::settingsDividerSkip);
		box->addRow(
			object_ptr<Ui::BoxContentDivider>(box),
			style::margins());
	}
	box->addRow(
		object_ptr<Ui::FlatLabel>(box, title, st::settingsSectionTitle),
		st::settingsSectionTitlePadding);
}

not_null<Ui::SettingsButton*> AddToggle(
		not_null<Ui::GenericBox*> box,
		const QString &text,
		bool value,
		Fn<void(bool)> save) {
	const auto button = box->addRow(
		object_ptr<Ui::PillButton>(
			box,
			rpl::single(text),
			st::settingsToggle),
		style::margins());
	button->toggleOn(rpl::single(value));
	button->toggledChanges(
	) | rpl::on_next(std::move(save), button->lifetime());
	return button;
}

void AddAbout(not_null<Ui::GenericBox*> box, const QString &text) {
	box->addRow(
		object_ptr<Ui::FlatLabel>(box, text, st::boxDividerLabel),
		st::settingsAboutPadding);
}

// A page of the settings, which goes back to their list.
void SetupPage(not_null<Ui::GenericBox*> box, const QString &title) {
	SetupSettingsHeader(box, title, true);
}

void FinishPage(not_null<Ui::GenericBox*> box) {
	box->addSkip(st::settingsBottomSkip);
}

// Telegram's cover over the settings: our picture, name, number and
// username, which open our profile.
void AddCover(
		not_null<Ui::GenericBox*> box,
		not_null<Core::Service*> service,
		Fn<void()> showProfile) {
	const auto cover = box->addRow(
		object_ptr<Ui::AbstractButton>(box),
		style::margins());
	cover->resize(st::settingsBoxWidth, st::settingsCoverHeight);
	if (showProfile) {
		cover->setClickedCallback(showProfile);
	} else {
		cover->setAttribute(Qt::WA_TransparentForMouseEvents);
	}
	const auto name = Ui::CreateChild<Ui::FlatLabel>(
		cover,
		st::settingsCoverName);
	const auto status = Ui::CreateChild<Ui::FlatLabel>(
		cover,
		st::settingsCoverStatus);
	for (const auto label : { name, status }) {
		label->setAttribute(Qt::WA_TransparentForMouseEvents);
	}
	struct State {
		QImage userpic;
	};
	const auto state = cover->lifetime().make_state<State>();
	const auto title = [=] {
		const auto &profile = service->selfProfile();
		return profile.name.isEmpty()
			? service->account().number
			: profile.name;
	};
	cover->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(cover);
		const auto size = st::settingsCoverPhotoSize;
		Ui::PaintUserpic(
			p,
			QRect(st::settingsCoverPhotoPosition, QSize(size, size)),
			state->userpic,
			service->account().aci,
			title());
	}, cover->lifetime());
	const auto refresh = [=] {
		const auto &profile = service->selfProfile();
		state->userpic = profile.avatar.isNull()
			? QImage()
			: Ui::PrepareUserpic(profile.avatar, st::settingsCoverPhotoSize);
		auto details = QStringList{ service->account().number };
		if (!profile.username.isEmpty()) {
			details.push_back(u"@"_q + profile.username);
		}
		name->setText(title());
		status->setText(details.join(u" \u2022 "_q));
		const auto left = st::settingsCoverTextLeft;
		const auto available = cover->width()
			- left
			- st::settingsCoverTextRight;
		name->resizeToWidth(std::min(available, name->textMaxWidth()));
		status->resizeToWidth(std::min(available, status->textMaxWidth()));
		name->moveToLeft(left, st::settingsCoverNameTop);
		status->moveToLeft(left, st::settingsCoverStatusTop);
		cover->update();
	};
	refresh();
	service->selfProfileChanges(
	) | rpl::on_next(refresh, cover->lifetime());
}

void NotificationsPage(
		not_null<Ui::GenericBox*> box,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	SetupPage(box, u"Notifications and Sounds"_q);
	AddSection(box, u"Notifications"_q, true);
	AddToggle(
		box,
		u"Desktop notifications"_q,
		Core::NotificationsSetting(),
		Core::SetNotificationsSetting);
	AddToggle(
		box,
		u"Show sender and message"_q,
		Core::NotificationPreviewSetting(),
		Core::SetNotificationPreviewSetting);
	AddToggle(
		box,
		u"Sound"_q,
		Core::NotificationSoundSetting(),
		Core::SetNotificationSoundSetting);
	const auto cooldown = AddToggle(
		box,
		u"Notification cooldown"_q,
		Core::NotificationCooldownSetting(),
		Core::SetNotificationCooldownSetting);
	const auto cooldownTime = box->addRow(
		object_ptr<Ui::SlideWrap<Ui::SettingsButton>>(
			box,
			object_ptr<Ui::PillButton>(
				box,
				rpl::single(u"Cooldown time"_q),
				st::settingsToggle)),
		style::margins());
	cooldownTime->toggleOn(cooldown->toggledValue());
	cooldownTime->finishAnimating();
	AddRightLabel(
		cooldownTime->entity(),
		st::settingsToggle,
		rpl::single(rpl::empty) | rpl::then(
			Core::SettingsChanges()
		) | rpl::map([] {
			return CooldownText(Core::NotificationCooldownTimeSetting());
		}));
	cooldownTime->entity()->setClickedCallback([=] {
		showBox(Box(CooldownBox));
	});
	FinishPage(box);
}

// Signal-Desktop's Settings > Chats > Generate link previews: a setting of
// the account, so once it's off on the phone it's off here too.
void AddLinkPreviews(
		not_null<Ui::GenericBox*> box,
		Core::Service *service) {
	AddSection(box, u"Link previews"_q);
	const auto allowed = [=] {
		return !service || service->phoneSettings().linkPreviews;
	};
	const auto changes = [=]() -> rpl::producer<> {
		return rpl::single(rpl::empty) | rpl::then(rpl::merge(
			Core::SettingsChanges(),
			(service
				? (service->phoneSettingsValue() | rpl::to_empty)
				: rpl::producer<>(rpl::never<>()))));
	};
	const auto button = box->addRow(
		object_ptr<Ui::PillButton>(
			box,
			rpl::single(u"Generate link previews"_q),
			st::settingsLockableToggle),
		style::margins());
	button->toggleOn(changes() | rpl::map([=] {
		return allowed() && Core::LinkPreviewsSetting();
	}), true);
	changes() | rpl::on_next([=] {
		button->setToggleLocked(!allowed());
	}, button->lifetime());
	button->setClickedCallback([=] {
		if (allowed()) {
			Core::SetLinkPreviewsSetting(!Core::LinkPreviewsSetting());
		}
	});
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			changes() | rpl::map([=] {
				return allowed()
					? u"Retrieve link previews directly from websites for "
						"messages you send."_q
					: u"Turned off for your account. To turn link previews "
						"on, open Signal on your phone and go to "
						"Settings > Chats."_q;
			}),
			st::boxDividerLabel),
		st::settingsAboutPadding);
}

void ChatPage(
		not_null<Ui::GenericBox*> box,
		Core::Service *service,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	SetupPage(box, u"Chat Settings"_q);
	AddSection(box, u"Reactions"_q, true);
	AddToggle(
		box,
		u"Recently used reactions"_q,
		Core::RecentReactionsSetting(),
		Core::SetRecentReactionsSetting);
	AddAbout(
		box,
		u"The reactions in a message's menu start with the ones you used "
			"last. Off, they're the ones you chose on your phone."_q);
	AddLinkPreviews(box, service);
	// Signal-Desktop's Settings > Data usage > Sent media quality.
	AddSection(box, u"Media"_q);
	AddToggle(
		box,
		u"Send photos in high quality"_q,
		Core::HighQualityMediaSetting(),
		Core::SetHighQualityMediaSetting);
	AddAbout(
		box,
		u"Sending high quality media will use more data."_q);
	// Like Telegram's Settings > Advanced > Spell checker.
	AddSection(box, u"Spell checker"_q);
	AddToggle(
		box,
		u"Spell checker"_q,
		Core::SpellcheckerSetting(),
		Spelling::SetSpellcheckerEnabled);
	AddToggle(
		box,
		u"Download dictionaries automatically"_q,
		Core::AutoDownloadDictionariesSetting(),
		Spelling::SetAutoDownload);
	const auto manage = box->addRow(
		object_ptr<Ui::PillButton>(
			box,
			rpl::single(u"Manage dictionaries"_q),
			st::settingsToggle),
		style::margins());
	manage->setClickedCallback([=] {
		showBox(Box(Spelling::ManageDictionariesBox));
	});
	FinishPage(box);
}

// Asks to restart for a new interface scale, which otherwise applies
// from the next start, like Telegram's.
void RestartBox(not_null<Ui::GenericBox*> box) {
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"Restart Shingo now to change the zoom level? Otherwise it "
				"changes the next time Shingo starts."_q,
			st::boxLabel),
		st::boxPadding);
	box->addButton(rpl::single(u"Restart"_q), [=] {
		Core::Sandbox::Instance().restart();
	});
	box->addButton(rpl::single(u"Later"_q), [=] {
		box->closeBox();
	});
}

// Signal-Desktop's Settings > Appearance with Telegram's theme cards,
// night mode and interface scale.
void AppearancePage(
		not_null<Ui::GenericBox*> box,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	SetupPage(box, u"Appearance"_q);
	AddSection(box, u"Theme"_q, true);
	box->addRow(CreateThemeCards(box), style::margins());

	AddSection(box, u"Night mode"_q);
	const auto system = box->addRow(
		object_ptr<Ui::PillButton>(
			box,
			rpl::single(u"Match the system's dark mode"_q),
			st::settingsToggle),
		style::margins());
	// Picking a theme can stop following the desktop.
	system->toggleOn(rpl::single(rpl::empty) | rpl::then(
		Core::SettingsChanges()
	) | rpl::map(Theme::AutoNightMode));
	system->toggledChanges(
	) | rpl::on_next(Theme::SetAutoNightMode, system->lifetime());
	const auto night = box->addRow(
		object_ptr<Ui::SlideWrap<Ui::SettingsButton>>(
			box,
			object_ptr<Ui::PillButton>(
				box,
				rpl::single(u"Night mode"_q),
				st::settingsToggle)),
		style::margins());
	night->toggleOn(system->toggledValue() | rpl::map(!rpl::mappers::_1));
	night->finishAnimating();
	night->entity()->toggleOn(Theme::IsNightModeValue());
	night->entity()->toggledChanges(
	) | rpl::on_next(Theme::SetNightMode, night->lifetime());

	AddSection(box, u"Chat color"_q);
	const auto color = box->addRow(
		object_ptr<Ui::PillButton>(
			box,
			rpl::single(u"Default chat color"_q),
			st::settingsToggle),
		style::margins());
	AddRightLabel(
		color,
		st::settingsToggle,
		rpl::single(rpl::empty) | rpl::then(
			Core::SettingsChanges()
		) | rpl::map([] {
			return Theme::DefaultChatThemeEmoji().isEmpty()
				? u"Theme's own"_q
				: QString();
		}));
	AddChatColorSwatch(color, st::settingsToggle.padding.right());
	color->setClickedCallback([=] {
		showBox(Box(DefaultChatColorBox));
	});
	AddAbout(
		box,
		u"Chats without a color of their own have this one. The "
			"wallpaper is in each chat's menu."_q);

	AddSection(box, u"Effects"_q);
	AddToggle(
		box,
		u"Blur behind messages"_q,
		Core::BlurSetting(),
		Core::SetBlurSetting);
	AddAbout(
		box,
		u"Messages and notices that let a chat's wallpaper through "
			"blur it, like frosted glass."_q);

	// Signal's zoom level is Telegram's interface scale.
	AddSection(box, u"Zoom level"_q);
	const auto offerRestart = [=](int scale) {
		Core::SetInterfaceScaleSetting(scale);
		showBox(Box(RestartBox));
	};
	const auto screen = box->addRow(
		object_ptr<Ui::PillButton>(
			box,
			rpl::single(u"Match the screen"_q),
			st::settingsToggle),
		style::margins());
	screen->toggleOn(rpl::single(rpl::empty) | rpl::then(
		Core::SettingsChanges()
	) | rpl::map([] {
		return (Core::InterfaceScaleSetting() == style::kScaleAuto);
	}));
	screen->toggledChanges(
	) | rpl::filter([](bool matches) {
		return matches != (Core::InterfaceScaleSetting() == style::kScaleAuto);
	}) | rpl::on_next([=](bool matches) {
		if (matches) {
			offerRestart(style::kScaleAuto);
		} else {
			Core::SetInterfaceScaleSetting(style::Scale());
		}
	}, screen->lifetime());
	box->addRow(
		CreateScaleSlider(box, [=](int scale) {
			if (scale != style::Scale()) {
				offerRestart(scale);
			} else {
				Core::SetInterfaceScaleSetting(scale);
			}
		}),
		st::settingsScalePadding);
	FinishPage(box);
}

// Signal-Desktop's Settings > Calls with Telegram's "Speakers and Camera".
void CallsPage(
		not_null<Ui::GenericBox*> box,
		Calls::Devices *devices,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	SetupPage(box, u"Calls"_q);
	if (devices) {
		struct Kind {
			QString title;
			Fn<std::vector<QString>()> names;
			Fn<int()> chosen;
			Fn<void(int)> choose;
		};
		const auto device = [&](Kind kind) {
			const auto button = box->addRow(
				object_ptr<Ui::PillButton>(
					box,
					rpl::single(kind.title),
					st::settingsToggle),
				style::margins());
			AddRightLabel(
				button,
				st::settingsToggle,
				rpl::single(rpl::empty) | rpl::then(
					devices->changes()
				) | rpl::map([=] {
					const auto names = kind.names();
					const auto index = kind.chosen();
					return (index >= 0 && index < int(names.size()))
						? names[index]
						: u"None"_q;
				}));
			button->setClickedCallback([=] {
				showBox(Box(
					ChooseDeviceBox,
					kind.title,
					kind.names(),
					kind.chosen(),
					kind.choose));
			});
		};
		AddSection(box, u"Devices"_q, true);
		device({
			.title = u"Speakers"_q,
			.names = [=] { return devices->speakers(); },
			.chosen = [=] { return devices->speaker(); },
			.choose = [=](int index) { devices->chooseSpeaker(index); },
		});
		device({
			.title = u"Microphone"_q,
			.names = [=] { return devices->microphones(); },
			.chosen = [=] { return devices->microphone(); },
			.choose = [=](int index) { devices->chooseMicrophone(index); },
		});
		device({
			.title = u"Camera"_q,
			.names = [=] { return devices->cameras(); },
			.chosen = [=] { return devices->camera(); },
			.choose = [=](int index) { devices->chooseCamera(index); },
		});
	}
	AddSection(box, u"Calls"_q, !devices);
	AddToggle(
		box,
		u"Enable incoming calls"_q,
		Core::IncomingCallsSetting(),
		Core::SetIncomingCallsSetting);
	AddToggle(
		box,
		u"Play calling sounds"_q,
		Core::CallSoundsSetting(),
		Core::SetCallSoundsSetting);
	AddToggle(
		box,
		u"Always relay calls"_q,
		Core::AlwaysRelayCallsSetting(),
		Core::SetAlwaysRelayCallsSetting);
	AddAbout(
		box,
		u"Calls go through Signal's server, so even your contacts "
			"don't learn your IP address. The quality is lower."_q);
	FinishPage(box);
}

void AdvancedPage(not_null<Ui::GenericBox*> box) {
	SetupPage(box, u"Advanced"_q);
	AddSection(box, u"System integration"_q, true);
	AddToggle(
		box,
		u"Show tray icon"_q,
		Core::TrayIconSetting(),
		Core::SetTrayIconSetting);
	FinishPage(box);
}

} // namespace

void SettingsBox(
		not_null<Ui::GenericBox*> box,
		bool trayAvailable,
		Core::Service *service,
		Calls::Devices *devices,
		SettingsActions actions) {
	SetupSettingsHeader(box, u"Settings"_q, false);
	if (service) {
		AddCover(box, service, actions.showProfile);
		box->addRow(
			object_ptr<Ui::BoxContentDivider>(box),
			style::margins());
	}
	box->addSkip(st::settingsCategoriesSkip);

	const auto showBox = actions.showBox;
	const auto category = [&](
			const QString &text,
			const style::icon &icon,
			Fn<void()> open) {
		const auto button = box->addRow(
			object_ptr<Ui::PillButton>(
				box,
				rpl::single(text),
				st::settingsCategoryButton),
			style::margins());
		Ui::AddButtonIcon(button, icon);
		button->setClickedCallback(std::move(open));
	};
	if (const auto showProfile = actions.showProfile) {
		category(u"My Account"_q, st::settingsIconAccount, showProfile);
	}
	category(
		u"Notifications and Sounds"_q,
		st::settingsIconNotifications,
		[=] { showBox(Box(NotificationsPage, showBox)); });
	category(u"Appearance"_q, st::settingsIconAppearance, [=] {
		showBox(Box(AppearancePage, showBox));
	});
	category(u"Chat Settings"_q, st::settingsIconChat, [=] {
		showBox(Box(ChatPage, service, showBox));
	});
	category(u"Calls"_q, st::settingsIconCalls, [=] {
		showBox(Box(CallsPage, devices, showBox));
	});
	if (trayAvailable) {
		category(u"Advanced"_q, st::settingsIconAdvanced, [=] {
			showBox(Box(AdvancedPage));
		});
	}

	box->addSkip(st::settingsCategoriesSkip);

	// Signal-Desktop's Settings > General shows which device this is.
	if (service) {
		box->addRow(
			object_ptr<Ui::BoxContentDivider>(box),
			style::margins());
		box->addSkip(st::settingsCategoriesSkip);
		const auto device = box->addRow(
			object_ptr<Ui::PillButton>(
				box,
				rpl::single(u"Device name"_q),
				st::settingsToggle),
			style::margins());
		AddRightLabel(
			device,
			st::settingsToggle,
			rpl::single(rpl::empty) | rpl::then(
				service->accountChanges()
			) | rpl::map([=] {
				return service->account().deviceName;
			}));
		// How to rename it shows when the name is clicked.
		const auto about = box->addRow(
			object_ptr<Ui::SlideWrap<Ui::FlatLabel>>(
				box,
				object_ptr<Ui::FlatLabel>(
					box,
					u"To change the name of this device, open Signal on "
						"your phone and go to Settings > Linked devices."_q,
					st::boxDividerLabel),
				st::settingsAboutPadding),
			style::margins());
		about->hide(anim::type::instant);
		device->setClickedCallback([=] {
			about->toggle(!about->toggled(), anim::type::normal);
		});
		box->addSkip(st::settingsCategoriesSkip);
	}
}

void SetupSettingsHeader(
		not_null<Ui::GenericBox*> box,
		const QString &title,
		bool back) {
	box->setStyle(st::settingsBox);
	box->setNoContentMargin(true);
	box->setWidth(st::settingsBoxWidth);
	auto header = object_ptr<Ui::RpWidget>(box);
	const auto raw = header.data();
	raw->resize(st::settingsBoxWidth, st::settingsHeaderHeight);
	auto left = st::settingsHeaderTitleLeft;
	if (back) {
		const auto button = Ui::CreateChild<Ui::IconButton>(
			raw,
			st::settingsHeaderBack);
		button->setClickedCallback([=] {
			box->closeBox();
		});
		left = button->width();
	}
	const auto label = Ui::CreateChild<Ui::FlatLabel>(
		raw,
		title,
		st::boxTitle);
	label->moveToLeft(left, st::settingsHeaderTitleTop);
	box->setPinnedToTopContent(std::move(header));
	box->addTopButton(st::settingsHeaderClose, [=] {
		box->getDelegate()->hideLayer();
	});
}

} // namespace Window
