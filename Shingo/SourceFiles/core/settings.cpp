// This file is part of Shingo, a native Signal client.
#include "core/settings.h"

#include "core/integrations.h"

#include <QtCore/QSettings>

namespace Core {
namespace {

constexpr auto kDefaultNotificationCooldown = 60;

[[nodiscard]] QSettings Settings() {
	return QSettings(WorkingDir() + u"settings.ini"_q, QSettings::IniFormat);
}

[[nodiscard]] rpl::event_stream<> &Changes() {
	static auto result = rpl::event_stream<>();
	return result;
}

[[nodiscard]] bool Get(const QString &key, bool fallback) {
	return Settings().value(key, fallback).toBool();
}

void Set(const QString &key, bool value) {
	Settings().setValue(key, value);
	Changes().fire({});
}

// Group ids have characters QSettings keys can't, so the keys are hex.
[[nodiscard]] QString ChatKey(
		const QString &group,
		const QString &conversationId) {
	return group + '/' + QString::fromLatin1(
		conversationId.toUtf8().toHex());
}

[[nodiscard]] CallAudioDevice GetAudioDevice(const QString &key) {
	auto settings = Settings();
	return {
		.index = settings.value(key + u"/index"_q, 0).toInt(),
		.name = settings.value(key + u"/name"_q).toString(),
		.id = settings.value(key + u"/id"_q).toString(),
	};
}

void SetAudioDevice(const QString &key, const CallAudioDevice &device) {
	auto settings = Settings();
	settings.setValue(key + u"/index"_q, device.index);
	settings.setValue(key + u"/name"_q, device.name);
	settings.setValue(key + u"/id"_q, device.id);
	Changes().fire({});
}

[[nodiscard]] QString WallpaperKey(const QString &conversationId) {
	return ChatKey(u"wallpapers"_q, conversationId);
}

[[nodiscard]] QString ThemeKey(const QString &conversationId) {
	return ChatKey(u"themes"_q, conversationId);
}

} // namespace

bool NightModeSetting() {
	return Get(u"night_mode"_q, false);
}

void SetNightModeSetting(bool enabled) {
	Set(u"night_mode"_q, enabled);
}

QString DayThemeSetting() {
	return Settings().value(u"theme/day"_q, u"light"_q).toString();
}

void SetDayThemeSetting(const QString &theme) {
	Settings().setValue(u"theme/day"_q, theme);
	Changes().fire({});
}

QString NightThemeSetting() {
	return Settings().value(u"theme/night"_q, u"dark"_q).toString();
}

void SetNightThemeSetting(const QString &theme) {
	Settings().setValue(u"theme/night"_q, theme);
	Changes().fire({});
}

QString DefaultChatThemeSetting() {
	return Settings().value(u"theme/chat"_q).toString();
}

void SetDefaultChatThemeSetting(const QString &emoji) {
	Settings().setValue(u"theme/chat"_q, emoji);
	Changes().fire({});
}

int InterfaceScaleSetting() {
	return Settings().value(u"interface_scale"_q, 0).toInt();
}

void SetInterfaceScaleSetting(int scale) {
	Settings().setValue(u"interface_scale"_q, scale);
	Changes().fire({});
}

bool AutoNightModeSetting() {
	return Get(u"auto_night_mode"_q, true);
}

void SetAutoNightModeSetting(bool enabled) {
	Set(u"auto_night_mode"_q, enabled);
}

bool NotificationsSetting() {
	return Get(u"notifications"_q, true);
}

void SetNotificationsSetting(bool enabled) {
	Set(u"notifications"_q, enabled);
}

bool NotificationPreviewSetting() {
	return Get(u"notification_preview"_q, true);
}

void SetNotificationPreviewSetting(bool enabled) {
	Set(u"notification_preview"_q, enabled);
}

bool NotificationSoundSetting() {
	return Get(u"notification_sound"_q, true);
}

void SetNotificationSoundSetting(bool enabled) {
	Set(u"notification_sound"_q, enabled);
}

bool NotificationCooldownSetting() {
	return Get(u"notification_cooldown"_q, false);
}

void SetNotificationCooldownSetting(bool enabled) {
	Set(u"notification_cooldown"_q, enabled);
}

int NotificationCooldownTimeSetting() {
	const auto seconds = Settings().value(
		u"notification_cooldown_time"_q,
		kDefaultNotificationCooldown).toInt();
	return (seconds > 0) ? seconds : kDefaultNotificationCooldown;
}

void SetNotificationCooldownTimeSetting(int seconds) {
	Settings().setValue(u"notification_cooldown_time"_q, seconds);
	Changes().fire({});
}

bool AlwaysRelayCallsSetting() {
	return Get(u"always_relay_calls"_q, false);
}

void SetAlwaysRelayCallsSetting(bool enabled) {
	Set(u"always_relay_calls"_q, enabled);
}

bool IncomingCallsSetting() {
	return Get(u"calls/incoming"_q, true);
}

void SetIncomingCallsSetting(bool enabled) {
	Set(u"calls/incoming"_q, enabled);
}

bool CallSoundsSetting() {
	return Get(u"calls/sounds"_q, true);
}

void SetCallSoundsSetting(bool enabled) {
	Set(u"calls/sounds"_q, enabled);
}

CallAudioDevice CallMicrophoneSetting() {
	return GetAudioDevice(u"calls/microphone"_q);
}

void SetCallMicrophoneSetting(const CallAudioDevice &device) {
	SetAudioDevice(u"calls/microphone"_q, device);
}

CallAudioDevice CallSpeakerSetting() {
	return GetAudioDevice(u"calls/speaker"_q);
}

void SetCallSpeakerSetting(const CallAudioDevice &device) {
	SetAudioDevice(u"calls/speaker"_q, device);
}

QByteArray CallCameraSetting() {
	return Settings().value(u"calls/camera"_q).toByteArray();
}

void SetCallCameraSetting(const QByteArray &id) {
	Settings().setValue(u"calls/camera"_q, id);
	Changes().fire({});
}

bool TrayIconSetting() {
	return Get(u"close_to_tray"_q, false);
}

void SetTrayIconSetting(bool enabled) {
	Set(u"close_to_tray"_q, enabled);
}

bool InfoPanelSetting() {
	return Get(u"info_panel"_q, false);
}

void SetInfoPanelSetting(bool shown) {
	Set(u"info_panel"_q, shown);
}

Data::ExportOptions ExportOptionsSetting() {
	auto settings = Settings();
	settings.beginGroup(u"export"_q);
	const auto defaults = Data::ExportOptions();
	const auto get = [&](const QString &key, bool fallback) {
		return settings.value(key, fallback).toBool();
	};
	return {
		.photos = get(u"photos"_q, defaults.photos),
		.videos = get(u"videos"_q, defaults.videos),
		.voiceMessages = get(u"voice_messages"_q, defaults.voiceMessages),
		.stickers = get(u"stickers"_q, defaults.stickers),
		.gifs = get(u"gifs"_q, defaults.gifs),
		.files = get(u"files"_q, defaults.files),
		.sizeLimit = settings.value(
			u"size_limit"_q,
			defaults.sizeLimit).toLongLong(),
		.html = get(u"html"_q, defaults.html),
		.json = get(u"json"_q, defaults.json),
	};
}

void SetExportOptionsSetting(const Data::ExportOptions &options) {
	auto settings = Settings();
	settings.beginGroup(u"export"_q);
	settings.setValue(u"photos"_q, options.photos);
	settings.setValue(u"videos"_q, options.videos);
	settings.setValue(u"voice_messages"_q, options.voiceMessages);
	settings.setValue(u"stickers"_q, options.stickers);
	settings.setValue(u"gifs"_q, options.gifs);
	settings.setValue(u"files"_q, options.files);
	settings.setValue(u"size_limit"_q, qlonglong(options.sizeLimit));
	settings.setValue(u"html"_q, options.html);
	settings.setValue(u"json"_q, options.json);
	settings.endGroup();
	Changes().fire({});
}

QString ExportPathSetting() {
	return Settings().value(u"export/path"_q).toString();
}

void SetExportPathSetting(const QString &path) {
	Settings().setValue(u"export/path"_q, path);
	Changes().fire({});
}

bool BlurSetting() {
	return Get(u"theme/blur"_q, false);
}

void SetBlurSetting(bool enabled) {
	Set(u"theme/blur"_q, enabled);
}

bool RecentReactionsSetting() {
	return Get(u"chat/recent_reactions"_q, true);
}

void SetRecentReactionsSetting(bool enabled) {
	Set(u"chat/recent_reactions"_q, enabled);
}

QStringList UsedReactionsSetting() {
	return Settings().value(u"chat/used_reactions"_q).toStringList();
}

void SetUsedReactionsSetting(const QStringList &list) {
	Settings().setValue(u"chat/used_reactions"_q, list);
	Changes().fire({});
}

bool LinkPreviewsSetting() {
	return Get(u"chat/link_previews"_q, true);
}

void SetLinkPreviewsSetting(bool enabled) {
	Set(u"chat/link_previews"_q, enabled);
}

bool HighQualityMediaSetting() {
	return Get(u"chat/high_quality_media"_q, false);
}

void SetHighQualityMediaSetting(bool enabled) {
	Set(u"chat/high_quality_media"_q, enabled);
}

bool SpellcheckerSetting() {
	return Get(u"spellcheck/enabled"_q, true);
}

void SetSpellcheckerSetting(bool enabled) {
	Set(u"spellcheck/enabled"_q, enabled);
}

bool AutoDownloadDictionariesSetting() {
	return Get(u"spellcheck/auto_download"_q, true);
}

void SetAutoDownloadDictionariesSetting(bool enabled) {
	Set(u"spellcheck/auto_download"_q, enabled);
}

std::vector<int> DictionariesSetting() {
	auto result = std::vector<int>();
	for (const auto &id : Settings().value(u"spellcheck/dictionaries"_q)
			.toStringList()) {
		if (const auto value = id.toInt()) {
			result.push_back(value);
		}
	}
	return result;
}

void SetDictionariesSetting(const std::vector<int> &ids) {
	auto list = QStringList();
	for (const auto id : ids) {
		list.push_back(QString::number(id));
	}
	Settings().setValue(u"spellcheck/dictionaries"_q, list);
	Changes().fire({});
}

QStringList RecentEmojiSetting() {
	return Settings().value(u"emoji/recent"_q).toStringList();
}

void SetRecentEmojiSetting(const QStringList &list) {
	Settings().setValue(u"emoji/recent"_q, list);
	Changes().fire({});
}

QStringList EmojiVariantsSetting() {
	return Settings().value(u"emoji/variants"_q).toStringList();
}

void SetEmojiVariantsSetting(const QStringList &list) {
	Settings().setValue(u"emoji/variants"_q, list);
	Changes().fire({});
}

QString ChatWallpaperSetting(const QString &conversationId) {
	return Settings().value(WallpaperKey(conversationId)).toString();
}

void SetChatWallpaperSetting(
		const QString &conversationId,
		const QString &wallpaper) {
	auto settings = Settings();
	if (wallpaper.isEmpty()) {
		settings.remove(WallpaperKey(conversationId));
	} else {
		settings.setValue(WallpaperKey(conversationId), wallpaper);
	}
	Changes().fire({});
}

QStringList ThemedChatsSetting() {
	auto settings = Settings();
	settings.beginGroup(u"themes"_q);
	auto result = QStringList();
	for (const auto &key : settings.childKeys()) {
		result.push_back(QString::fromUtf8(
			QByteArray::fromHex(key.toLatin1())));
	}
	return result;
}

bool ThemeWallpapersSplitSetting() {
	return Get(u"theme_wallpapers_split"_q, false);
}

void SetThemeWallpapersSplitSetting() {
	Set(u"theme_wallpapers_split"_q, true);
}

QString ChatThemeSetting(const QString &conversationId) {
	return Settings().value(ThemeKey(conversationId)).toString();
}

void SetChatThemeSetting(
		const QString &conversationId,
		const QString &emoji) {
	auto settings = Settings();
	if (emoji.isEmpty()) {
		settings.remove(ThemeKey(conversationId));
	} else {
		settings.setValue(ThemeKey(conversationId), emoji);
	}
	Changes().fire({});
}

rpl::producer<> SettingsChanges() {
	return Changes().events();
}

} // namespace Core
