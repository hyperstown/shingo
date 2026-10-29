// This file is part of Shingo, a native Signal client.
#include "window/window_settings_box.h"

#include "chat_helpers/dictionaries_box.h"
#include "chat_helpers/spelling.h"
#include "core/settings.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/labels.h"

#include "styles/style_layers.h"
#include "styles/style_window.h"

namespace Window {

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

	if (trayAvailable) {
		section(u"Window"_q);
		toggle(
			u"Keep running in the tray when closed"_q,
			Core::CloseToTraySetting(),
			Core::SetCloseToTraySetting);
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
