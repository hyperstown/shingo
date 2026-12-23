// This file is part of Shingo, a native Signal client.
#include "media/media_files.h"

#include "base/invoke_queued.h"
#include "core/core_api.h"
#include "data/data_types.h"
#include "media/media_prepare.h"
#include "ui/toast/toast.h"

#include <QtCore/QDateTime>
#include <QtCore/QDir>
#include <QtCore/QFileInfo>
#include <QtCore/QMimeDatabase>
#include <QtCore/QPointer>
#include <QtCore/QRegularExpression>
#include <QtCore/QSaveFile>
#include <QtCore/QStandardPaths>
#include <QtCore/QUrl>
#include <QtCore/QUuid>
#include <QtGui/QDesktopServices>
#include <QtWidgets/QFileDialog>

namespace Media {
namespace {

// Types the system runs or installs rather than shows.
[[nodiscard]] bool Runs(const QMimeType &type) {
	constexpr auto kTypes = std::array{
		"application/x-executable", // Scripts too.
		"application/x-ms-dos-executable",
		"application/x-msi",
		"application/x-ms-shortcut",
		"application/x-bat",
		"application/java-archive",
		"application/x-java-jnlp-file",
		"application/x-desktop",
		"application/vnd.debian.binary-package",
		"application/x-rpm",
		"application/vnd.flatpak",
		"application/vnd.flatpak.ref",
		"application/vnd.snap",
	};
	// JSON is JavaScript there, so a script.
	return !type.inherits(u"application/json"_q)
		&& ranges::any_of(kTypes, [&](const char *name) {
			return type.inherits(QString::fromLatin1(name));
		});
}

// Some systems go by the name first, some only by what's in the file.
[[nodiscard]] bool Runs(const QString &path) {
	const auto database = QMimeDatabase();
	return Runs(database.mimeTypeForFile(path))
		|| Runs(database.mimeTypeForFile(path, QMimeDatabase::MatchContent));
}

// The name it was sent with. The sender chose it, so it's never a path.
[[nodiscard]] QString SentName(const Data::Attachment &attachment) {
	return QFileInfo(attachment.fileName).fileName();
}

} // namespace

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

bool IsDangerous(const QString &name) {
	// Signal-Desktop's isFileDangerous.
	static const auto kNames = QRegularExpression(
		u"\\.(ADE|ADP|APK|BAT|CAB|CHM|CMD|COM|CPL|DIAGCAB|DLL|DMG|EXE|HTA|INF"
		"|INS|ISP|JAR|JS|JSE|LIB|LNK|MDE|MHT|MSC|MSI|MSP|MST|NSH|PIF|PS1|PSC1"
		"|PSM1|PSRC|REG|SCR|SCT|SETTINGCONTENT-MS|SHB|SYS|VB|VBE|VBS|VXD|WSC"
		"|WSF|WSH)(\\.|\\s)*?$"_q,
		(QRegularExpression::CaseInsensitiveOption
			| QRegularExpression::UseUnicodePropertiesOption));
	return kNames.match(name).hasMatch();
}

QString DangerousText() {
	return u"Attachment type not allowed for security reasons."_q;
}

void OpenAttachment(
		not_null<QWidget*> parent,
		const Data::Attachment &attachment) {
	if (IsDangerous(attachment.fileName)) {
		Ui::Toast::Show(parent, DangerousText());
		return;
	}
	// Each in a folder of its own, so the copy keeps the name it was sent
	// with.
	const auto folder = TemporaryDir()
		+ u"open/"_q
		+ QUuid::createUuid().toString(QUuid::WithoutBraces);
	const auto name = SentName(attachment);
	const auto target = folder
		+ '/'
		+ (name.isEmpty() ? QFileInfo(attachment.path).fileName() : name);
	if (!QDir().mkpath(folder) || !SaveFile(attachment.path, target)) {
		return;
	}
	QFile::setPermissions(target, QFile::ReadOwner | QFile::WriteOwner);
	if (Runs(target)) {
		QDir(folder).removeRecursively();
		// Once whoever was clicked is done with the click.
		InvokeQueued(parent.get(), [=] {
			SaveAttachmentAs(parent, attachment);
		});
		return;
	}
	QDesktopServices::openUrl(QUrl::fromLocalFile(target));
}

void SaveAttachmentAs(
		not_null<QWidget*> parent,
		const Data::Attachment &attachment) {
	if (IsDangerous(attachment.fileName)) {
		Ui::Toast::Show(parent, DangerousText());
		return;
	}
	const auto path = attachment.path;
	const auto suffix = QFileInfo(path).suffix();
	const auto sent = SentName(attachment);
	const auto name = sent.isEmpty()
		? (u"shingo_"_q
			+ QDateTime::currentDateTime().toString(u"yyyy-MM-dd_HH-mm-ss"_q)
			+ (suffix.isEmpty() ? QString() : ('.' + suffix)))
		: sent;
	const auto weak = QPointer<QWidget>(parent.get());
	const auto target = QFileDialog::getSaveFileName(
		parent,
		u"Save File"_q,
		QDir(QStandardPaths::writableLocation(
			QStandardPaths::DownloadLocation)).filePath(name));
	if (!target.isEmpty() && !SaveFile(path, target) && weak) {
		Ui::Toast::Show(weak.data(), u"Couldn't save the file."_q);
	}
}

} // namespace Media
