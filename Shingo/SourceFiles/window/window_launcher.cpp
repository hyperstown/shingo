// This file is part of Shingo, a native Signal client.
#include "window/window_launcher.h"

#include "core/flavor.h"
#include "core/sandbox.h"

#include <QtCore/QDir>
#include <QtCore/QFile>
#include <QtCore/QFileInfo>
#include <QtCore/QSaveFile>
#include <QtCore/QStandardPaths>

#include <gio/gio.hpp>
#if __has_include(<giounix/giounix.hpp>)
#include <giounix/giounix.hpp>
#else // __has_include(<giounix/giounix.hpp>)
#define GioUnix Gio
#endif // !__has_include(<giounix/giounix.hpp>)

namespace Window {
namespace {

const auto kIconPath = u"icons/hicolor/scalable/apps/shingo.svg"_q;

// Marks the entries we wrote, which we may rewrite.
const auto kGeneratedKey = u"X-Shingo-Generated=true"_q;

[[nodiscard]] QByteArray ReadFile(const QString &path) {
	auto file = QFile(path);
	return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray();
}

// Quoted when needed, as the Desktop Entry spec has it.
[[nodiscard]] QString ExecValue(QString path) {
	const auto reserved = u" \t\n\"'\\><~|&;$*?#()`"_q;
	if (ranges::none_of(path, [&](QChar c) { return reserved.contains(c); })) {
		return path;
	}
	for (const auto c : { u"\\"_q, u"\""_q, u"`"_q, u"$"_q }) {
		path.replace(c, u"\\"_q + c);
	}
	return '"' + path + '"';
}

[[nodiscard]] QByteArray Entry() {
	auto lines = QString::fromUtf8(ReadFile(u":/gui/linux/shingo.desktop"_q))
		.split('\n');
	for (auto &line : lines) {
		if (line.startsWith(u"Exec="_q)) {
			line = u"Exec="_q
				+ ExecValue(Core::Sandbox::ExecutablePath())
				+ u" %u"_q;
		} else if (line.startsWith(u"Name="_q)) {
			line = u"Name="_q + Core::AppName();
		} else if (line.startsWith(u"StartupWMClass="_q)) {
			line = u"StartupWMClass="_q + Core::AppId();
		}
	}
	while (!lines.isEmpty() && lines.back().isEmpty()) {
		lines.pop_back();
	}
	lines.push_back(kGeneratedKey);
	return (lines.join('\n') + '\n').toUtf8();
}

void Write(const QString &path, const QByteArray &data) {
	if (ReadFile(path) == data) {
		return;
	}
	QDir().mkpath(QFileInfo(path).absolutePath());
	auto file = QSaveFile(path);
	if (file.open(QIODevice::WriteOnly)) {
		file.write(data);
		file.commit();
	}
}

} // namespace

void InstallLauncher() {
	const auto kEntryName = Core::AppId() + u".desktop"_q;
	const auto existing = QStandardPaths::locate(
		QStandardPaths::ApplicationsLocation,
		kEntryName);
	if (!existing.isEmpty()
			&& !ReadFile(existing).contains(kGeneratedKey.toUtf8())) {
		return;
	}
	Write(
		QStandardPaths::writableLocation(QStandardPaths::ApplicationsLocation)
			+ '/'
			+ kEntryName,
		Entry());

	// Like Telegram Desktop's InstallLauncher, the icon is ours again on
	// every start, so a new one replaces what an older version wrote.
	Write(
		QStandardPaths::writableLocation(QStandardPaths::GenericDataLocation)
			+ '/'
			+ kIconPath,
		ReadFile(u":/gui/art/shingo.svg"_q));
}

void HandleLinks(const QString &scheme) {
	using namespace gi::repository;

	const auto entry = (Core::AppId() + u".desktop"_q).toStdString();
	Gio::AppInfo app = GioUnix::DesktopAppInfo::new_(entry);
	if (!app) {
		qWarning() << "No launcher to open links with:" << entry.c_str();
		return;
	}
	const auto type = u"x-scheme-handler/%1"_q.arg(scheme).toStdString();
	const auto done = app.set_as_default_for_type(type);
	if (!done) {
		qWarning() << "Can't open links:" << done.error().message_().c_str();
	}
}

} // namespace Window
