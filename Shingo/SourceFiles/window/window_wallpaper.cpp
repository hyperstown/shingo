// This file is part of Shingo, a native Signal client.
#include "window/window_wallpaper.h"

#include "base/random.h"
#include "core/integrations.h"
#include "core/settings.h"
#include "window/window_theme.h"
#include "ui/image/image_prepare.h"
#include "ui/painter.h"
#include <QtCore/QDir>
#include <QtCore/QFile>
#include <QtGui/QImageReader>
#include "styles/palette.h"

namespace Window::Theme {
namespace {

constexpr auto kWallpapersFolder = "wallpapers/";
// Telegram's pattern, drawn as tall as the chat, see tdesktop's
// ui/chat/chat_theme.cpp. It's read once, at most this big.
constexpr auto kPattern = ":/gui/art/background.tgv";
constexpr auto kPatternMaxSize = 2960;
// Telegram's default pattern intensity, 50: by day the pattern lightens
// and darkens the gradient, by night the gradient shows through it on
// black, at half its brightness.
constexpr auto kPatternOpacity = 0.5;
constexpr auto kNightPatternOpacity = 0.5;
constexpr auto kNightPatternSaturation = 0.7f;
constexpr auto kNightPatternLightness = 0.62f;
constexpr auto kGradientSide = 128;
// Pictures are kept at most this big.
constexpr auto kImageMaxSide = 2560;
constexpr auto kImageQuality = 90;
// The chat and the thumbnails of the box want a pattern each.
constexpr auto kPatternCacheSize = 4;

// Frosted glass blurs a quarter size copy, which spreads it further for
// the same work.
constexpr auto kBlurDownscale = 4;
constexpr auto kBlurRadius = 10;
// Previews show the pattern a bit bigger than a chat does, like
// Telegram's previews of themes: a preview pixel per this many of the
// pattern's.
constexpr auto kPreviewPatternPixels = 3.3;

[[nodiscard]] rpl::event_stream<QString> &Changes() {
	static auto result = rpl::event_stream<QString>();
	return result;
}

[[nodiscard]] Wallpaper Pattern(std::initializer_list<uint32> colors) {
	auto result = Wallpaper{ .type = Wallpaper::Type::Pattern };
	for (const auto color : colors) {
		result.colors.push_back(QColor::fromRgb(color));
	}
	return result;
}

[[nodiscard]] Wallpaper Color(uint32 color) {
	return {
		.type = Wallpaper::Type::Color,
		.colors = { QColor::fromRgb(color) },
	};
}

[[nodiscard]] const QImage &PatternOriginal() {
	static const auto result = Images::Read({
		.path = QString::fromLatin1(kPattern),
		.maxSize = QSize(kPatternMaxSize, kPatternMaxSize),
		.gzipSvg = true,
	}).image;
	return result;
}

// The pattern as tall as `height` pixels, null if it can't be read.
[[nodiscard]] QImage PatternTile(int height) {
	static auto cache = std::vector<std::pair<int, QImage>>();
	const auto &original = PatternOriginal();
	if (original.isNull() || height <= 0) {
		return QImage();
	}
	const auto i = ranges::find(cache, height, &std::pair<int, QImage>::first);
	if (i != end(cache)) {
		return i->second;
	}
	if (cache.size() == kPatternCacheSize) {
		cache.erase(begin(cache));
	}
	cache.emplace_back(
		height,
		original.scaledToHeight(height, Qt::SmoothTransformation));
	return cache.back().second;
}

// The pattern for `size`: tiles side by side on whole pixels, an odd
// number of them centered like Telegram's, so no seams show between them.
[[nodiscard]] QImage PatternMask(QSize size) {
	const auto ratio = style::DevicePixelRatio();
	const auto pixels = size * ratio;
	const auto tile = PatternTile(pixels.height());
	if (tile.isNull()) {
		return QImage();
	}
	auto result = QImage(pixels, QImage::Format_ARGB32_Premultiplied);
	result.fill(Qt::transparent);
	{
		auto p = QPainter(&result);
		const auto count = (pixels.width() + tile.width() - 1) / tile.width();
		const auto columns = (count / 2) * 2 + 1;
		const auto shift = (pixels.width() - columns * tile.width()) / 2;
		for (auto column = 0; column != columns; ++column) {
			p.drawImage(shift + column * tile.width(), 0, tile);
		}
	}
	result.setDevicePixelRatio(ratio);
	return result;
}

// The middle of the pattern for a small preview, about as big as in a
// chat.
[[nodiscard]] QImage PreviewMask(QSize size) {
	const auto &original = PatternOriginal();
	if (original.isNull()) {
		return QImage();
	}
	const auto region = (QSizeF(size) * kPreviewPatternPixels).toSize(
		).boundedTo(original.size());
	const auto ratio = style::DevicePixelRatio();
	auto result = original.copy(QRect(
		QPoint(
			(original.width() - region.width()) / 2,
			(original.height() - region.height()) / 2),
		region)).scaled(
			size * ratio,
			Qt::IgnoreAspectRatio,
			Qt::SmoothTransformation);
	result.setDevicePixelRatio(ratio);
	return result;
}

// Pastel gradients made vivid for the doodles on black, like the colors
// of Telegram's dark patterns.
[[nodiscard]] std::vector<QColor> NightPatternColors(
		const std::vector<QColor> &colors) {
	auto result = std::vector<QColor>();
	for (const auto &color : colors) {
		result.push_back(QColor::fromHslF(
			std::max(color.hslHueF(), 0.f),
			std::max(color.hslSaturationF(), kNightPatternSaturation),
			kNightPatternLightness));
	}
	return result;
}

void PaintPattern(
		QPainter &p,
		QSize size,
		const std::vector<QColor> &colors,
		const QImage &mask) {
	const auto ratio = style::DevicePixelRatio();
	const auto rect = QRect(QPoint(), size);
	const auto night = IsNightMode() && !mask.isNull();
	const auto gradient = Images::GenerateGradient(
		QSize(kGradientSide, kGradientSide),
		night ? NightPatternColors(colors) : colors);
	auto hq = PainterHighQualityEnabler(p);
	if (!night) {
		p.drawImage(rect, gradient);
		if (!mask.isNull()) {
			p.setCompositionMode(QPainter::CompositionMode_SoftLight);
			p.setOpacity(kPatternOpacity);
			p.drawImage(0, 0, mask);
		}
		return;
	}
	auto layer = QImage(size * ratio, QImage::Format_ARGB32_Premultiplied);
	layer.setDevicePixelRatio(ratio);
	{
		auto q = QPainter(&layer);
		auto hq = PainterHighQualityEnabler(q);
		q.setCompositionMode(QPainter::CompositionMode_Source);
		q.drawImage(rect, gradient);
		q.setCompositionMode(QPainter::CompositionMode_DestinationIn);
		q.drawImage(0, 0, mask);
	}
	p.fillRect(rect, Qt::black);
	p.setOpacity(kNightPatternOpacity);
	p.drawImage(0, 0, layer);
}

[[nodiscard]] QImage LoadImage(const QString &path) {
	static auto cache = std::pair<QString, QImage>();
	if (cache.first != path) {
		cache = { path, QImage(Core::WorkingDir() + path) };
	}
	return cache.second;
}

// Like a photo filling the chat: scaled to cover it, centered.
void PaintCover(QPainter &p, QSize size, const QImage &image) {
	const auto scale = std::max(
		size.width() / float64(image.width()),
		size.height() / float64(image.height()));
	const auto drawn = QSizeF(image.size()) * scale;
	auto hq = PainterHighQualityEnabler(p);
	p.drawImage(
		QRectF(
			QPointF(
				(size.width() - drawn.width()) / 2.,
				(size.height() - drawn.height()) / 2.),
			drawn),
		image);
}

[[nodiscard]] QImage Prepare(
		const Wallpaper &wallpaper,
		QSize size,
		bool preview) {
	const auto ratio = style::DevicePixelRatio();
	auto result = QImage(size * ratio, QImage::Format_ARGB32_Premultiplied);
	result.setDevicePixelRatio(ratio);
	auto p = QPainter(&result);
	const auto image = (wallpaper.type == Wallpaper::Type::Image)
		? LoadImage(wallpaper.path)
		: QImage();
	if (wallpaper.type == Wallpaper::Type::Pattern) {
		PaintPattern(
			p,
			size,
			wallpaper.colors,
			preview ? PreviewMask(size) : PatternMask(size));
	} else if (wallpaper.type == Wallpaper::Type::Color) {
		p.fillRect(QRect(QPoint(), size), wallpaper.colors.front());
	} else if (!image.isNull()) {
		PaintCover(p, size, image);
	} else {
		auto hq = PainterHighQualityEnabler(p);
		p.drawImage(QRect(QPoint(), size), ChatBackground());
	}
	return result;
}

} // namespace

QString Wallpaper::serialize() const {
	const auto hex = [](const QColor &color) {
		return color.name(QColor::HexRgb).mid(1);
	};
	switch (type) {
	case Type::Default: return QString();
	case Type::Pattern: {
		auto list = QStringList();
		for (const auto &color : colors) {
			list.push_back(hex(color));
		}
		return u"pattern:"_q + list.join(',');
	}
	case Type::Color: return u"color:"_q + hex(colors.front());
	case Type::Image: return u"image:"_q + path;
	}
	Unexpected("Type in Wallpaper::serialize.");
}

Wallpaper Wallpaper::Parse(const QString &value) {
	const auto colon = value.indexOf(':');
	const auto kind = value.left(colon);
	const auto data = value.mid(colon + 1);
	auto colors = std::vector<QColor>();
	for (const auto &part : data.split(',')) {
		const auto color = QColor(u'#' + part);
		if (!color.isValid()) {
			colors.clear();
			break;
		}
		colors.push_back(color);
	}
	if (kind == u"pattern"_q && !colors.empty()) {
		return { .type = Type::Pattern, .colors = std::move(colors) };
	} else if (kind == u"color"_q && colors.size() == 1) {
		return { .type = Type::Color, .colors = std::move(colors) };
	} else if (kind == u"image"_q && !data.isEmpty()) {
		return { .type = Type::Image, .path = data };
	}
	return {};
}

std::vector<Wallpaper> WallpaperPresets() {
	return {
		Wallpaper(),
		Pattern({ 0xdbddbb, 0x6ba587, 0xd5d88d, 0x88b884 }), // Telegram's.
		Pattern({ 0x8adbf2, 0x888dec, 0xe39fea, 0x679ced }),
		Pattern({ 0xfec496, 0xdd6cb9, 0x962fbf, 0x4f5bd5 }),
		Pattern({ 0xb4daf0, 0x8ab8e6, 0xd8ecf7, 0x6fa0d8 }),
		Pattern({ 0xf5e1c9, 0xd7a982, 0xf0cfa8, 0xc58f63 }),
		Pattern({ 0xe8d8f8, 0xb9a3e3, 0xf3e6fb, 0x9b84d6 }),
		Pattern({ 0xd0f0c0, 0x7fc8a9, 0xe8f6d0, 0x5fa88a }),
		Pattern({ 0xffd6c9, 0xf09e9e, 0xffe9c7, 0xe0788a }),
		Color(0xe3d5c3),
		Color(0xb7d1b0),
		Color(0xa8c8dc),
		Color(0xc9b8e0),
		Color(0xe6b9c4),
		Color(0x8b9aa8),
	};
}

Wallpaper ChatWallpaper(const QString &conversationId) {
	auto result = Wallpaper::Parse(
		Core::ChatWallpaperSetting(conversationId));
	if (result.type == Wallpaper::Type::Image
		&& !QFile::exists(Core::WorkingDir() + result.path)) {
		return {};
	}
	return result;
}

void SetChatWallpaper(
		const QString &conversationId,
		const Wallpaper &wallpaper) {
	const auto was = ChatWallpaper(conversationId);
	if (was == wallpaper) {
		return;
	}
	Core::SetChatWallpaperSetting(conversationId, wallpaper.serialize());
	if (was.type == Wallpaper::Type::Image) {
		QFile::remove(Core::WorkingDir() + was.path);
	}
	NotifyChatWallpaperChanged(conversationId);
}

rpl::producer<QString> ChatWallpaperChanges() {
	return Changes().events();
}

std::optional<Wallpaper> ImportWallpaper(const QString &path) {
	auto reader = QImageReader(path);
	reader.setAutoTransform(true);
	auto image = reader.read();
	if (image.isNull()) {
		return std::nullopt;
	} else if (image.width() > kImageMaxSide
		|| image.height() > kImageMaxSide) {
		image = image.scaled(
			kImageMaxSide,
			kImageMaxSide,
			Qt::KeepAspectRatio,
			Qt::SmoothTransformation);
	}
	const auto folder = Core::WorkingDir() + QString::fromLatin1(kWallpapersFolder);
	QDir().mkpath(folder);
	const auto name = QString::fromLatin1(kWallpapersFolder)
		+ QString::number(base::RandomValue<uint64>(), 16)
		+ u".jpg"_q;
	const auto saved = image.convertToFormat(QImage::Format_RGB32).save(
		Core::WorkingDir() + name,
		"JPG",
		kImageQuality);
	if (!saved) {
		return std::nullopt;
	}
	return Wallpaper{ .type = Wallpaper::Type::Image, .path = name };
}

QImage PrepareWallpaper(const Wallpaper &wallpaper, QSize size) {
	return Prepare(wallpaper, size, false);
}

QImage BlurWallpaper(const QImage &wallpaper) {
	if (wallpaper.isNull()) {
		return QImage();
	}
	auto small = wallpaper.scaled(
		std::max(wallpaper.width() / kBlurDownscale, 1),
		std::max(wallpaper.height() / kBlurDownscale, 1),
		Qt::IgnoreAspectRatio,
		Qt::SmoothTransformation);
	small.setDevicePixelRatio(1.);
	return Images::BlurLargeImage(std::move(small), kBlurRadius);
}

void PaintFrost(
		QPainter &p,
		const QPainterPath &path,
		const QImage &blurred,
		QPointF offset,
		float64 scale) {
	auto brush = QBrush(blurred);
	brush.setTransform(QTransform()
		.translate(-offset.x(), -offset.y())
		.scale(scale, scale));
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(Qt::NoPen);
	p.setBrush(brush);
	p.drawPath(path);
}

QImage PrepareWallpaperPreview(const Wallpaper &wallpaper, QSize size) {
	return Prepare(wallpaper, size, true);
}

std::optional<QColor> WallpaperServiceBg(const Wallpaper &wallpaper) {
	auto average = QColor();
	switch (wallpaper.type) {
	case Wallpaper::Type::Default: return std::nullopt;
	case Wallpaper::Type::Pattern:
	case Wallpaper::Type::Color: {
		auto red = 0, green = 0, blue = 0;
		for (const auto &color : wallpaper.colors) {
			red += color.red();
			green += color.green();
			blue += color.blue();
		}
		const auto count = int(wallpaper.colors.size());
		average = QColor(red / count, green / count, blue / count);
	} break;
	case Wallpaper::Type::Image: {
		const auto image = LoadImage(wallpaper.path);
		if (image.isNull()) {
			return std::nullopt;
		}
		average = image.scaled(
			1,
			1,
			Qt::IgnoreAspectRatio,
			Qt::SmoothTransformation).pixelColor(0, 0);
	} break;
	}
	// Mirrors ThemeAdjustedColor in tdesktop's ui/chat/chat_theme.cpp.
	const auto original = st::msgServiceBg->c;
	return QColor::fromHslF(
		std::max(average.hslHueF(), 0.f),
		average.hslSaturationF(),
		original.lightnessF(),
		original.alphaF());
}

void NotifyChatWallpaperChanged(const QString &conversationId) {
	Changes().fire_copy(conversationId);
}

} // namespace Window::Theme
