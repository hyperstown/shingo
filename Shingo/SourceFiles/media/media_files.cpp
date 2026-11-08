// This file is part of Shingo, a native Signal client.
#include "media/media_files.h"

#include "core/core_api.h"
#include "media/media_prepare.h"

#include <QtCore/QDir>
#include <QtCore/QFileInfo>
#include <QtCore/QSaveFile>
#include <QtCore/QUrl>
#include <QtCore/QUuid>
#include <QtGui/QDesktopServices>

namespace Media {

QByteArray ReadFile(const QString &path) {
	const auto utf8 = path.toUtf8();
	const auto buffer = shingo_read_file(
		reinterpret_cast<const uint8_t*>(utf8.constData()),
		utf8.size());
	auto result = QByteArray(
		reinterpret_cast<const char*>(buffer.data),
		qsizetype(buffer.len));
	shingo_buffer_free(buffer);
	return result;
}

bool SaveFile(const QString &path, const QString &target) {
	const auto data = ReadFile(path);
	auto file = QSaveFile(target);
	return !data.isEmpty()
		&& file.open(QIODevice::WriteOnly)
		&& (file.write(data) == data.size())
		&& file.commit();
}

void OpenFile(const QString &path, const QString &name) {
	// Each in a folder of its own, so the copy keeps the name it was sent
	// with.
	const auto folder = TemporaryDir()
		+ u"open/"_q
		+ QUuid::createUuid().toString(QUuid::WithoutBraces);
	const auto shown = QFileInfo(name).fileName();
	const auto target = folder
		+ '/'
		+ (shown.isEmpty() ? QFileInfo(path).fileName() : shown);
	if (!QDir().mkpath(folder) || !SaveFile(path, target)) {
		return;
	}
	QFile::setPermissions(target, QFile::ReadOwner | QFile::WriteOwner);
	QDesktopServices::openUrl(QUrl::fromLocalFile(target));
}

} // namespace Media
