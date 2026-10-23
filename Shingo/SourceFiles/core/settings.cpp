// This file is part of Shingo, a native Signal client.
#include "core/settings.h"

#include "core/integrations.h"

#include <QtCore/QSettings>

namespace Core {
namespace {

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

} // namespace

bool NightModeSetting() {
	return Get(u"night_mode"_q, false);
}

void SetNightModeSetting(bool enabled) {
	Set(u"night_mode"_q, enabled);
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

bool CloseToTraySetting() {
	return Get(u"close_to_tray"_q, true);
}

void SetCloseToTraySetting(bool enabled) {
	Set(u"close_to_tray"_q, enabled);
}

bool InfoPanelSetting() {
	return Get(u"info_panel"_q, false);
}

void SetInfoPanelSetting(bool shown) {
	Set(u"info_panel"_q, shown);
}

rpl::producer<> SettingsChanges() {
	return Changes().events();
}

} // namespace Core
