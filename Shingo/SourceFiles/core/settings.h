// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"

namespace Core {

// UI preferences, kept next to the database in settings.ini.
[[nodiscard]] bool NightModeSetting();
void SetNightModeSetting(bool enabled);

// Night mode follows the desktop's dark mode, like Telegram's
// auto-night mode. On by default.
[[nodiscard]] bool AutoNightModeSetting();
void SetAutoNightModeSetting(bool enabled);

// The color themes for day and for night mode: "light", "dawn",
// "classic" or "day", and "dark", "dusk", "night" or "tinted".
[[nodiscard]] QString DayThemeSetting();
void SetDayThemeSetting(const QString &theme);
[[nodiscard]] QString NightThemeSetting();
void SetNightThemeSetting(const QString &theme);

// The color theme of chats that have none of their own, like Signal's
// default chat color: its emoji, empty for Telegram's colors.
[[nodiscard]] QString DefaultChatThemeSetting();
void SetDefaultChatThemeSetting(const QString &emoji);

// Telegram's interface scale in percent, 0 to follow the screen. It
// applies from the next start.
[[nodiscard]] int InterfaceScaleSetting();
void SetInterfaceScaleSetting(int scale);

[[nodiscard]] bool NotificationsSetting();
void SetNotificationsSetting(bool enabled);

// Whether notifications show who wrote and what, or just that something
// arrived.
[[nodiscard]] bool NotificationPreviewSetting();
void SetNotificationPreviewSetting(bool enabled);

[[nodiscard]] bool NotificationSoundSetting();
void SetNotificationSoundSetting(bool enabled);

// A chat that gets many messages notifies for the first one and stays
// quiet for the cooldown after it, in seconds. Off by default.
[[nodiscard]] bool NotificationCooldownSetting();
void SetNotificationCooldownSetting(bool enabled);
[[nodiscard]] int NotificationCooldownTimeSetting();
void SetNotificationCooldownTimeSetting(int seconds);

// Calls go through Signal's relay even with our contacts, so they don't
// learn our IP address, like Signal's "Always relay calls". Off by default.
[[nodiscard]] bool AlwaysRelayCallsSetting();
void SetAlwaysRelayCallsSetting(bool enabled);

// Signal's "Enable incoming calls": when off, calls to us are ignored.
// On by default.
[[nodiscard]] bool IncomingCallsSetting();
void SetIncomingCallsSetting(bool enabled);

// Signal's "Play calling sounds": the ringtone and the end of calls. On
// by default.
[[nodiscard]] bool CallSoundsSetting();
void SetCallSoundsSetting(bool enabled);

// A microphone or speakers for calls as Signal-Desktop remembers them:
// where they were in the calls library's list, whose first is the
// system's default, and what they are, to find them again there.
struct CallAudioDevice {
	int index = 0;
	QString name;
	QString id;
};
[[nodiscard]] CallAudioDevice CallMicrophoneSetting();
void SetCallMicrophoneSetting(const CallAudioDevice &device);
[[nodiscard]] CallAudioDevice CallSpeakerSetting();
void SetCallSpeakerSetting(const CallAudioDevice &device);

// The camera's id from Qt Multimedia, empty for the system's default.
[[nodiscard]] QByteArray CallCameraSetting();
void SetCallCameraSetting(const QByteArray &id);

// The tray icon is shown, and closing the window keeps Shingo running
// there, like Telegram's "Show tray icon". Off by default.
[[nodiscard]] bool TrayIconSetting();
void SetTrayIconSetting(bool enabled);

// The chat info column is open next to the chat.
[[nodiscard]] bool InfoPanelSetting();
void SetInfoPanelSetting(bool shown);

// What the last chat export included, and where it went.
[[nodiscard]] Data::ExportOptions ExportOptionsSetting();
void SetExportOptionsSetting(const Data::ExportOptions &options);
// Empty for Downloads/Shingo.
[[nodiscard]] QString ExportPathSetting();
void SetExportPathSetting(const QString &path);

// A chat's wallpaper as Window::Theme::Wallpaper writes it, empty for
// the default.
[[nodiscard]] QString ChatWallpaperSetting(const QString &conversationId);
void SetChatWallpaperSetting(
	const QString &conversationId,
	const QString &wallpaper);

// The emoji of a chat's theme, empty for none.
[[nodiscard]] QString ChatThemeSetting(const QString &conversationId);
void SetChatThemeSetting(const QString &conversationId, const QString &emoji);
// The chats that have a theme.
[[nodiscard]] QStringList ThemedChatsSetting();

// Themes once came with their wallpaper; whether the themed chats got it
// as their own since.
[[nodiscard]] bool ThemeWallpapersSplitSetting();
void SetThemeWallpapersSplitSetting();

// The emoji picked lately, newest first.
[[nodiscard]] QStringList RecentEmojiSetting();
void SetRecentEmojiSetting(const QStringList &list);

// The skin tones picked for emoji that have them, as the colored emoji.
[[nodiscard]] QStringList EmojiVariantsSetting();
void SetEmojiVariantsSetting(const QStringList &list);

// Messages and notices frost the chat's wallpaper behind them.
[[nodiscard]] bool BlurSetting();
void SetBlurSetting(bool enabled);

// The quick reactions in a message's menu start with the ones we used
// last, Telegram-like; off, they're Signal's preferred ones from the phone.
[[nodiscard]] bool RecentReactionsSetting();
void SetRecentReactionsSetting(bool enabled);
// The emoji we reacted with, the latest first.
[[nodiscard]] QStringList UsedReactionsSetting();
void SetUsedReactionsSetting(const QStringList &list);

// Fetching previews of links we write from their websites, like
// Signal's "Generate link previews". Received previews always show.
[[nodiscard]] bool LinkPreviewsSetting();
void SetLinkPreviewsSetting(bool enabled);

// Photos sent at Signal-Desktop's high quality rather than its standard
// one, its "Sent media quality". Each send can choose otherwise.
[[nodiscard]] bool HighQualityMediaSetting();
void SetHighQualityMediaSetting(bool enabled);

// Underlining misspelled words, with the dictionaries enabled by their
// language ids, and downloading the ones for our languages by itself.
[[nodiscard]] bool SpellcheckerSetting();
void SetSpellcheckerSetting(bool enabled);
[[nodiscard]] bool AutoDownloadDictionariesSetting();
void SetAutoDownloadDictionariesSetting(bool enabled);
[[nodiscard]] std::vector<int> DictionariesSetting();
void SetDictionariesSetting(const std::vector<int> &ids);

// Fires whenever one of the settings above changes.
[[nodiscard]] rpl::producer<> SettingsChanges();

} // namespace Core
