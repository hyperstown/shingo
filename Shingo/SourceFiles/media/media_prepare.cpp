// This file is part of Shingo, a native Signal client.
#include "media/media_prepare.h"

#include "base/flat_set.h"
#include "core/integrations.h"
#include "media/media_files.h"

#include <QtCore/QBuffer>
#include <QtCore/QDir>
#include <QtCore/QFileInfo>
#include <QtCore/QMimeData>
#include <QtCore/QMimeDatabase>
#include <QtCore/QUuid>
#include <QtGui/QImageReader>
#include <QtGui/QPainter>

namespace Media {
namespace {

// Signal-Desktop's MEDIA_QUALITY_LEVEL_DATA: its default level and the
// one it sends at high quality.
struct QualityLevel {
	int maxDimensions = 0;
	int quality = 0;
	qint64 size = 0;
	qint64 thresholdSize = 0;
};
constexpr auto kStandardQuality = QualityLevel{
	.maxDimensions = 1600,
	.quality = 70,
	.size = 1024 * 1024,
	.thresholdSize = 200 * 1024,
};
constexpr auto kHighQuality = QualityLevel{
	.maxDimensions = 4096,
	.quality = 75,
	.size = 3 * 1024 * 1024,
	.thresholdSize = 400 * 1024,
};
constexpr auto kScalableDimensions = std::array{ 3072, 2048, 1600, 1024, 768 };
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

[[nodiscard]] QByteArray EncodeJpeg(
		const QImage &image,
		int maxSide,
		int quality) {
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
	flat.save(&buffer, "JPEG", quality);
	return result;
}

[[nodiscard]] bool IsPhotoType(const QString &mime) {
	return (mime == u"image/jpeg"_q)
		|| (mime == u"image/png"_q)
		|| (mime == u"image/webp"_q)
		|| (mime == u"image/bmp"_q);
}

// Re-encodes a photo; std::nullopt if it can't be read as one.
[[nodiscard]] std::optional<Data::OutgoingFile> PreparePhoto(
		const QString &path,
		const QString &mime,
		const QualityLevel &level) {
	const auto image = ReadPhoto(path);
	if (image.isNull()) {
		return std::nullopt;
	}
	const auto keepFormat = (QFileInfo(path).size() <= level.thresholdSize)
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
	for (const auto side : kScalableDimensions) {
		if (side > level.maxDimensions) {
			continue;
		}
		encoded = EncodeJpeg(image, side, level.quality);
		if (encoded.size() <= level.size) {
			break;
		}
	}
	if (encoded.size() > level.size) {
		encoded = EncodeJpeg(image, kMinDimensions, level.quality);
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
	if (mime == u"image/webp"_q && QFileInfo(path).size() <= kStandardQuality.thresholdSize) {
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
	return PreparePhoto(path, mime, kStandardQuality);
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

std::vector<Data::OutgoingFile> DescribeFiles(const QStringList &paths) {
	const auto database = QMimeDatabase();
	auto result = std::vector<Data::OutgoingFile>();
	for (const auto &path : paths) {
		const auto info = QFileInfo(path);
		if (!info.isFile() || !info.isReadable()) {
			continue;
		}
		auto file = Data::OutgoingFile{
			.path = path,
			.contentType = database.mimeTypeForFile(info).name(),
			.fileName = info.fileName(),
		};
		if (file.contentType.startsWith(u"image/"_q)) {
			auto reader = QImageReader(path);
			reader.setAutoTransform(true);
			const auto size = reader.size();
			const auto turned = (reader.transformation()
				& QImageIOHandler::TransformationRotate90);
			file.dimensions = turned ? size.transposed() : size;
		}
		result.push_back(std::move(file));
	}
	return result;
}

Fn<std::vector<Data::OutgoingFile>()> FilesFromMimeData(
		not_null<const QMimeData*> data) {
	auto paths = QStringList();
	for (const auto &url : data->urls()) {
		if (url.isLocalFile()) {
			paths.push_back(url.toLocalFile());
		}
	}
	if (!paths.isEmpty()) {
		return [=] { return DescribeFiles(paths); };
	} else if (data->hasImage()) {
		const auto image = qvariant_cast<QImage>(data->imageData());
		return [=] {
			auto result = std::vector<Data::OutgoingFile>();
			if (auto file = SaveImage(image)) {
				result.push_back(std::move(*file));
			}
			return result;
		};
	}
	return nullptr;
}

std::optional<Data::OutgoingFile> SaveImage(const QImage &image) {
	if (image.isNull()) {
		return std::nullopt;
	}
	const auto target = TemporaryPath(u"png"_q);
	if (!image.save(target, "PNG")) {
		return std::nullopt;
	}
	return Data::OutgoingFile{
		.path = target,
		.contentType = u"image/png"_q,
		.dimensions = image.size(),
	};
}

bool IsPhoto(const Data::OutgoingFile &file) {
	return IsPhotoType(file.contentType) && !file.dimensions.isEmpty();
}

bool IsVisualMedia(const Data::OutgoingFile &file) {
	// Signal-Desktop's GoogleChrome.std.ts.
	static const auto types = base::flat_set<QString>{
		u"image/avif"_q,
		u"image/bmp"_q,
		u"image/gif"_q,
		u"image/jpeg"_q,
		u"image/webp"_q,
		u"image/x-xbitmap"_q,
		u"image/vnd.microsoft.icon"_q,
		u"image/ico"_q,
		u"image/icon"_q,
		u"image/x-icon"_q,
		u"image/apng"_q,
		u"image/png"_q,
		u"video/mp4"_q,
		u"video/ogg"_q,
		u"video/webm"_q,
	};
	return types.contains(file.contentType);
}

QImage ReadPhoto(const QString &path) {
	auto reader = QImageReader(path);
	reader.setAutoTransform(true);
	return reader.read();
}

std::vector<Data::OutgoingFile> PrepareFiles(
		std::vector<Data::OutgoingFile> files,
		bool highQuality) {
	const auto &level = highQuality ? kHighQuality : kStandardQuality;
	for (auto &file : files) {
		if (!IsPhoto(file)) {
			// Signal shows a GIF's size before it's downloaded.
			if (file.contentType != u"image/gif"_q) {
				file.dimensions = QSize();
			}
			continue;
		} else if (auto prepared = PreparePhoto(
				file.path,
				file.contentType,
				level)) {
			file = std::move(*prepared);
		} else {
			// Not a picture after all: it goes as a file.
			file.dimensions = QSize();
		}
	}
	return files;
}

} // namespace Media
