// This file is part of Shingo, a native Signal client.
#pragma once

class QPainter;
class QPainterPath;

namespace Window::Theme {

// A chat's wallpaper: the theme's own, Telegram's pattern over a
// gradient, a color or a picture. Only on this computer, like Telegram's
// wallpapers for a chat that the other side doesn't get.
struct Wallpaper {
	enum class Type {
		Default,
		Pattern,
		Color,
		Image,
	};
	Type type = Type::Default;
	std::vector<QColor> colors; // One for a color, four for a pattern.
	QString path; // A picture, relative to the data directory.

	[[nodiscard]] QString serialize() const;
	[[nodiscard]] static Wallpaper Parse(const QString &value);

	friend bool operator==(const Wallpaper &, const Wallpaper &) = default;
};

// What the wallpaper box offers besides pictures.
[[nodiscard]] std::vector<Wallpaper> WallpaperPresets();

[[nodiscard]] Wallpaper ChatWallpaper(const QString &conversationId);
// A picture the chat had and no longer uses is deleted.
void SetChatWallpaper(
	const QString &conversationId,
	const Wallpaper &wallpaper);
// The chats whose wallpaper or theme changed, empty for all of them.
[[nodiscard]] rpl::producer<QString> ChatWallpaperChanges();
void NotifyChatWallpaperChanged(const QString &conversationId);

// Keeps a copy of a picture for wallpapers, null if it can't be read.
[[nodiscard]] std::optional<Wallpaper> ImportWallpaper(const QString &path);

// The wallpaper drawn to fill `size`, at the screen's pixel ratio, for
// the current day or night mode.
[[nodiscard]] QImage PrepareWallpaper(
	const Wallpaper &wallpaper,
	QSize size);
// The background of dates and notices over a wallpaper, like Telegram's:
// the palette's, in the wallpaper's average hue. Empty for the theme's
// own background, which the palette is made for.
[[nodiscard]] std::optional<QColor> WallpaperServiceBg(
	const Wallpaper &wallpaper);

// A wallpaper as drawn, blurred and smaller, for frosted glass over it.
[[nodiscard]] QImage BlurWallpaper(const QImage &wallpaper);
// Fills `path` with the part of `blurred` under it, which covers what's
// at `offset` from the painter's origin, a pixel of it `scale` logical
// pixels.
void PaintFrost(
	QPainter &p,
	const QPainterPath &path,
	const QImage &blurred,
	QPointF offset,
	float64 scale);

// The same for a small preview: the pattern as big as in a chat,
// cropped, like Telegram's previews of themes.
[[nodiscard]] QImage PrepareWallpaperPreview(
	const Wallpaper &wallpaper,
	QSize size);

} // namespace Window::Theme
