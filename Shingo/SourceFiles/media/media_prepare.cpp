// This file is part of Shingo, a native Signal client.
#include "media/media_prepare.h"

#include "core/integrations.h"
#include "media/media_files.h"

#include <QtCore/QBuffer>
#include <QtCore/QDir>
#include <QtCore/QFileInfo>
#include <QtCore/QMimeDatabase>
#include <QtCore/QUuid>
#include <QtGui/QImageReader>
#include <QtGui/QPainter>

namespace Media {
namespace {

// Signal-Desktop's default quality level.
constexpr auto kSmallSize = 200 * 1024;
constexpr auto kTargetSize = 1024 * 1024;
constexpr auto kJpegQuality = 70;
constexpr auto kDimensions = std::array{ 1600, 1024, 768 };
constexpr auto kMinDimensions = 512;

// Signal-Desktop's THUMBNAIL_SIZE.
constexpr auto kQuoteThumbnailSize = 150;

// Signal-Desktop's processImageFile makes avatars at most this big.
constexpr auto kAvatarMaxSide = 512;
constexpr auto kAvatarQuality = 90;

[[nodiscard]] QString TemporaryPath(const QString &extension) {
	QDir().mkpath(TemporaryDir());
	return TemporaryDir()
		+ QUuid::createUuid().toString(QUuid::WithoutBraces)
		+ '.'
		+ extension;
}

[[nodiscard]] QByteArray EncodeJpeg(const QImage &image, int maxSide) {
	auto scaled = image;
	if (image.width() > maxSide || image.height() > maxSide) {
		scaled = image.scaled(
			maxSide,
			maxSide,
			Qt::KeepAspectRatio,
			Qt::SmoothTransformation);
	}
	// Transparency would turn black in a JPEG.
	auto flat = QImage(scaled.size(), QImage::Format_RGB32);
	flat.fill(Qt::white);
	{
		auto p = QPainter(&flat);
		p.drawImage(0, 0, scaled);
	}
	auto result = QByteArray();
	auto buffer = QBuffer(&result);
	buffer.open(QIODevice::WriteOnly);
	flat.save(&buffer, "JPEG", kJpegQuality);
	return result;
}

// Re-encodes a photo; std::nullopt if it can't be read as one.
[[nodiscard]] std::optional<Data::OutgoingFile> PreparePhoto(
		const QString &path,
		const QString &mime) {
	auto reader = QImageReader(path);
	reader.setAutoTransform(true);
	const auto image = reader.read();
	if (image.isNull()) {
		return std::nullopt;
	}
	const auto keepFormat = (QFileInfo(path).size() <= kSmallSize)
		&& (mime == u"image/png"_q || mime == u"image/jpeg"_q);
	if (keepFormat) {
		const auto png = (mime == u"image/png"_q);
		const auto target = TemporaryPath(png ? u"png"_q : u"jpg"_q);
		if (!image.save(target, png ? "PNG" : "JPEG", png ? -1 : 92)) {
			return std::nullopt;
		}
		return Data::OutgoingFile{
			.path = target,
			.contentType = mime,
			.dimensions = image.size(),
		};
	}
	auto encoded = QByteArray();
	for (const auto side : kDimensions) {
		encoded = EncodeJpeg(image, side);
		if (encoded.size() <= kTargetSize) {
			break;
		}
	}
	if (encoded.size() > kTargetSize) {
		encoded = EncodeJpeg(image, kMinDimensions);
	}
	const auto target = TemporaryPath(u"jpg"_q);
	auto file = QFile(target);
	if (!file.open(QIODevice::WriteOnly) || file.write(encoded) < 0) {
		return std::nullopt;
	}
	auto dimensions = QImageReader(target).size();
	return Data::OutgoingFile{
		.path = target,
		.contentType = u"image/jpeg"_q,
		.dimensions = dimensions,
	};
}

} // namespace

std::optional<Data::OutgoingFile> PrepareLinkPreviewImage(
		const QString &path,
		const QString &mime) {
	// Stickers keep their transparency, sent as WebP like Signal-Desktop
	// sends a sticker pack's cover.
	if (mime == u"image/webp"_q && QFileInfo(path).size() <= kSmallSize) {
		const auto size = QImageReader(path).size();
		const auto target = TemporaryPath(u"webp"_q);
		if (size.isValid() && QFile::copy(path, target)) {
			return Data::OutgoingFile{
				.path = target,
				.contentType = mime,
				.dimensions = size,
			};
		}
	}
	return PreparePhoto(path, mime);
}

QString PrepareAvatar(const QImage &original) {
	const auto side = std::min(original.width(), original.height());
	auto square = original.copy(
		(original.width() - side) / 2,
		(original.height() - side) / 2,
		side,
		side);
	if (side > kAvatarMaxSide) {
		square = square.scaled(
			kAvatarMaxSide,
			kAvatarMaxSide,
			Qt::IgnoreAspectRatio,
			Qt::SmoothTransformation);
	}
	// Transparency turns white, as JPEG has none.
	auto opaque = QImage(square.size(), QImage::Format_RGB32);
	opaque.fill(Qt::white);
	QPainter(&opaque).drawImage(0, 0, square);
	const auto path = TemporaryPath(u"jpg"_q);
	return opaque.save(path, "JPG", kAvatarQuality) ? path : QString();
}

QString PrepareQuoteThumbnail(const Data::Attachment &attachment) {
	const auto source = attachment.video()
		? attachment.thumbnail
		: attachment.shownInline()
		? attachment.path
		: QString();
	if (attachment.state != Data::AttachmentState::Ready
		|| source.isEmpty()) {
		return QString();
	}
	auto data = ReadFile(source);
	auto buffer = QBuffer(&data);
	auto reader = QImageReader(&buffer);
	reader.setAutoTransform(true);
	const auto size = kQuoteThumbnailSize;
	const auto original = reader.size();
	if (original.isValid()) {
		reader.setScaledSize(original.scaled(
			size,
			size,
			Qt::KeepAspectRatioByExpanding));
	}
	auto image = reader.read();
	if (image.isNull()) {
		return QString();
	}
	image = image.scaled(
		size,
		size,
		Qt::KeepAspectRatioByExpanding,
		Qt::SmoothTransformation);
	image = image.copy(
		(image.width() - size) / 2,
		(image.height() - size) / 2,
		size,
		size);
	const auto path = TemporaryPath(u"png"_q);
	return image.save(path, "PNG") ? path : QString();
}

QString TemporaryDir() {
	return Core::WorkingDir() + u"tmp/"_q;
}

void ClearTemporaryDir() {
	QDir(TemporaryDir()).removeRecursively();
}

std::vector<Data::OutgoingFile> PrepareFiles(const QStringList &paths) {
	const auto database = QMimeDatabase();
	auto result = std::vector<Data::OutgoingFile>();
	for (const auto &path : paths) {
		const auto info = QFileInfo(path);
		if (!info.isFile() || !info.isReadable()) {
			continue;
		}
		const auto mime = database.mimeTypeForFile(info).name();
		const auto photo = (mime == u"image/jpeg"_q)
			|| (mime == u"image/png"_q)
			|| (mime == u"image/webp"_q)
			|| (mime == u"image/bmp"_q);
		if (photo) {
			if (auto prepared = PreparePhoto(path, mime)) {
				result.push_back(std::move(*prepared));
				continue;
			}
		}
		auto file = Data::OutgoingFile{
			.path = path,
			.contentType = mime,
			.fileName = info.fileName(),
		};
		if (mime == u"image/gif"_q) {
			file.dimensions = QImageReader(path).size();
		}
		result.push_back(std::move(file));
	}
	return result;
}

std::optional<Data::OutgoingFile> PrepareImage(const QImage &image) {
	if (image.isNull()) {
		return std::nullopt;
	}
	const auto target = TemporaryPath(u"png"_q);
	if (!image.save(target, "PNG")) {
		return std::nullopt;
	}
	auto files = PrepareFiles({ target });
	if (files.empty()) {
		return std::nullopt;
	}
	return std::move(files.front());
}

} // namespace Media
