// This file is part of Shingo, a native Signal client.
#include "window/window_launcher.h"

#include <QtCore/QCoreApplication>
#include <QtCore/QDir>
#include <QtCore/QFile>
#include <QtCore/QFileInfo>
#include <QtCore/QSaveFile>
#include <QtCore/QStandardPaths>

namespace Window {
namespace {

const auto kEntryName = u"shingo.desktop"_q;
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
				+ ExecValue(QCoreApplication::applicationFilePath());
		}
	}
	while (!lines.isEmpty() && lines.back().isEmpty()) {
		lines.pop_back();
	}
	lines.push_back(kGeneratedKey);
	return (lines.join('\n') + '\n').toUtf8();
}

void Write(const QString &path, const QByteArray &data) {
	QDir().mkpath(QFileInfo(path).absolutePath());
	auto file = QSaveFile(path);
	if (file.open(QIODevice::WriteOnly)) {
		file.write(data);
		file.commit();
	}
}

} // namespace

void InstallLauncher() {
	const auto entry = Entry();
	const auto existing = QStandardPaths::locate(
		QStandardPaths::ApplicationsLocation,
		kEntryName);
	if (!existing.isEmpty()) {
		const auto current = ReadFile(existing);
		if (!current.contains(kGeneratedKey.toUtf8()) || current == entry) {
			return;
		}
	}
	Write(
		QStandardPaths::writableLocation(QStandardPaths::ApplicationsLocation)
			+ '/'
			+ kEntryName,
		entry);

	const auto icon = QStandardPaths::locate(
		QStandardPaths::GenericDataLocation,
		kIconPath);
	if (icon.isEmpty()) {
		Write(
			QStandardPaths::writableLocation(
				QStandardPaths::GenericDataLocation) + '/' + kIconPath,
			ReadFile(u":/gui/art/shingo.svg"_q));
	}
}

} // namespace Window
