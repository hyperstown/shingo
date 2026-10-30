// This file is part of Shingo, a native Signal client.
#include "window/window_settings_box.h"

#include "chat_helpers/dictionaries_box.h"
#include "chat_helpers/spelling.h"
#include "core/settings.h"
#include "ui/layers/generic_box.h"
#include "ui/qt_object_factory.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/checkbox.h"
#include "ui/widgets/labels.h"
#include "ui/wrap/slide_wrap.h"
#include "window/window_theme.h"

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

// A value at the right of a button, like Telegram's settings show.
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
		label->setText(text);
		label->resizeToWidth(label->textMaxWidth());
		label->moveToRight(st.padding.right(), st.padding.top(), width);
	}, label->lifetime());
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

} // namespace

void SettingsBox(
		not_null<Ui::GenericBox*> box,
		bool trayAvailable,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox) {
	box->setTitle(rpl::single(u"Settings"_q));
	box->setWidth(st::boxWideWidth);

	const auto section = [&](const QString &title) {
		box->addRow(
			object_ptr<Ui::FlatLabel>(box, title, st::settingsSectionTitle),
			st::settingsSectionTitlePadding);
	};
	const auto toggle = [&](
			const QString &text,
			bool value,
			Fn<void(bool)> save) {
		const auto button = box->addRow(
			object_ptr<Ui::SettingsButton>(
				box,
				rpl::single(text),
				st::settingsToggle),
			style::margins());
		button->toggleOn(rpl::single(value));
		button->toggledChanges(
		) | rpl::on_next(std::move(save), button->lifetime());
		return button;
	};

	section(u"Night mode"_q);
	toggle(
		u"Match the system's dark mode"_q,
		Theme::AutoNightMode(),
		Theme::SetAutoNightMode);

	section(u"Notifications"_q);
	toggle(
		u"Desktop notifications"_q,
		Core::NotificationsSetting(),
		Core::SetNotificationsSetting);
	toggle(
		u"Show sender and message"_q,
		Core::NotificationPreviewSetting(),
		Core::SetNotificationPreviewSetting);
	toggle(
		u"Sound"_q,
		Core::NotificationSoundSetting(),
		Core::SetNotificationSoundSetting);
	const auto cooldown = toggle(
		u"Notification cooldown"_q,
		Core::NotificationCooldownSetting(),
		Core::SetNotificationCooldownSetting);
	const auto cooldownTime = box->addRow(
		object_ptr<Ui::SlideWrap<Ui::SettingsButton>>(
			box,
			object_ptr<Ui::SettingsButton>(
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

	// Signal's Settings > Privacy > Advanced.
	section(u"Calls"_q);
	toggle(
		u"Always relay calls"_q,
		Core::AlwaysRelayCallsSetting(),
		Core::SetAlwaysRelayCallsSetting);
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			u"Calls go through Signal's server, so even your contacts "
				"don't learn your IP address. The quality is lower."_q,
			st::boxDividerLabel),
		st::settingsAboutPadding);

	if (trayAvailable) {
		section(u"System integration"_q);
		toggle(
			u"Show tray icon"_q,
			Core::TrayIconSetting(),
			Core::SetTrayIconSetting);
	}
	// Like Telegram's Settings > Advanced > Spell checker.
	section(u"Spell checker"_q);
	toggle(
		u"Spell checker"_q,
		Core::SpellcheckerSetting(),
		Spelling::SetSpellcheckerEnabled);
	toggle(
		u"Download dictionaries automatically"_q,
		Core::AutoDownloadDictionariesSetting(),
		Spelling::SetAutoDownload);
	const auto manage = box->addRow(
		object_ptr<Ui::SettingsButton>(
			box,
			rpl::single(u"Manage dictionaries"_q),
			st::settingsToggle),
		style::margins());
	manage->setClickedCallback([=] {
		showBox(Box(Spelling::ManageDictionariesBox));
	});

	box->addSkip(st::settingsBottomSkip);
	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

} // namespace Window
