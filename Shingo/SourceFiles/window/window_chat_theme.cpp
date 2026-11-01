// This file is part of Shingo, a native Signal client.
#include "window/window_chat_theme.h"

#include "core/settings.h"
#include "window/window_theme.h"

namespace Window::Theme {
namespace {

[[nodiscard]] QColor Hsl(int hue, float64 saturation, float64 lightness) {
	return QColor::fromHslF(
		((hue % 360) + 360) % 360 / 360.,
		saturation,
		lightness);
}

[[nodiscard]] QColor Alpha(QColor color, float64 alpha) {
	color.setAlphaF(alpha);
	return color;
}

[[nodiscard]] ChatTheme Make(
		const QString &emoji,
		std::initializer_list<uint32> wallpaper,
		int hue) {
	auto result = ChatTheme{ .emoji = emoji, .hue = hue };
	for (const auto color : wallpaper) {
		result.wallpaper.push_back(QColor::fromRgb(color));
	}
	return result;
}

} // namespace

Wallpaper ChatTheme::background() const {
	return { .type = Wallpaper::Type::Pattern, .colors = wallpaper };
}

const std::vector<ChatTheme> &ChatThemes() {
	static const auto result = std::vector<ChatTheme>{
		Make(
			QString::fromUtf8("\xF0\x9F\x90\xA5"), // Hatching chick.
			{ 0xfff5c2, 0xd8eaa0, 0xfde59b, 0xb8d98a },
			75),
		Make(
			QString::fromUtf8("\xE2\x9B\x84"), // Snowman.
			{ 0xd6f1ff, 0xa8d8f0, 0xe8f6fc, 0x8fc3e6 },
			195),
		Make(
			QString::fromUtf8("\xF0\x9F\x92\x8E"), // Gem.
			{ 0xb9d3ff, 0x7fa6f0, 0xd5e3ff, 0x6b8fe0 },
			220),
		Make(
			// Teacher.
			QString::fromUtf8("\xF0\x9F\x91\xA8\xE2\x80\x8D\xF0\x9F\x8F\xAB"),
			{ 0xc8eedf, 0x8ccdb3, 0xe0f5ec, 0x6fb89a },
			160),
		Make(
			QString::fromUtf8("\xF0\x9F\x8C\xB7"), // Tulip.
			{ 0xffd6e0, 0xf2a2b8, 0xffe6ec, 0xe58aa2 },
			345),
		Make(
			QString::fromUtf8("\xF0\x9F\x92\x9C"), // Purple heart.
			{ 0xe3d4fb, 0xb99ae8, 0xefe5fd, 0xa07fd8 },
			275),
		Make(
			QString::fromUtf8("\xF0\x9F\x8E\x84"), // Christmas tree.
			{ 0xd9f2cf, 0x9ccf8a, 0xeaf7e2, 0x7fb86c },
			125),
		Make(
			QString::fromUtf8("\xF0\x9F\x8E\xAE"), // Video game.
			{ 0xffe0c2, 0xf3b07c, 0xffedd8, 0xe69560 },
			28),
	};
	return result;
}

const ChatTheme *FindChatTheme(const QString &emoji) {
	const auto &list = ChatThemes();
	const auto i = ranges::find(list, emoji, &ChatTheme::emoji);
	return (emoji.isEmpty() || i == end(list)) ? nullptr : &*i;
}

QString ChatThemeEmoji(const QString &conversationId) {
	const auto emoji = Core::ChatThemeSetting(conversationId);
	return FindChatTheme(emoji) ? emoji : QString();
}

void SetChatThemeEmoji(const QString &conversationId, const QString &emoji) {
	if (ChatThemeEmoji(conversationId) == emoji) {
		return;
	}
	Core::SetChatThemeSetting(conversationId, emoji);
	NotifyChatWallpaperChanged(conversationId);
}

QString DefaultChatThemeEmoji() {
	const auto emoji = Core::DefaultChatThemeSetting();
	return FindChatTheme(emoji) ? emoji : QString();
}

void SetDefaultChatThemeEmoji(const QString &emoji) {
	if (DefaultChatThemeEmoji() == emoji) {
		return;
	}
	Core::SetDefaultChatThemeSetting(emoji);
	NotifyChatWallpaperChanged(QString());
}

const ChatTheme *ChatThemeFor(const QString &own) {
	return FindChatTheme(own.isEmpty() ? DefaultChatThemeEmoji() : own);
}

BubbleColors OutgoingBubbleColors(const ChatTheme &theme) {
	const auto hue = theme.hue;
	if (IsNightMode()) {
		return {
			.top = Hsl(hue, 0.45, 0.40),
			.bottom = Hsl(hue + 22, 0.50, 0.31),
			.shadow = Alpha(Qt::black, 0.25),
			.text = QColor(255, 255, 255),
			.date = Alpha(QColor(255, 255, 255), 0.6),
			.read = Hsl(hue, 0.75, 0.85),
			.name = Hsl(hue, 0.75, 0.85),
			.fileBg = Hsl(hue, 0.50, 0.62),
			.fileFg = QColor(255, 255, 255),
			.link = Hsl(hue, 0.85, 0.85),
		};
	}
	return {
		.top = Hsl(hue, 0.75, 0.90),
		.bottom = Hsl(hue + 18, 0.75, 0.83),
		.shadow = Alpha(Hsl(hue, 0.40, 0.45), 0.30),
		.text = QColor(0, 0, 0),
		.date = Hsl(hue, 0.45, 0.42),
		.read = Hsl(hue, 0.65, 0.40),
		.name = Hsl(hue, 0.60, 0.36),
		.fileBg = Hsl(hue, 0.55, 0.52),
		.fileFg = QColor(255, 255, 255),
		.link = Hsl(hue, 0.70, 0.36),
	};
}

Wallpaper ChatBackgroundFor(const QString &conversationId) {
	return ChatWallpaper(conversationId);
}

void SplitThemeWallpapers() {
	if (Core::ThemeWallpapersSplitSetting()) {
		return;
	}
	for (const auto &id : Core::ThemedChatsSetting()) {
		const auto theme = FindChatTheme(ChatThemeEmoji(id));
		if (theme && ChatWallpaper(id).type == Wallpaper::Type::Default) {
			SetChatWallpaper(id, theme->background());
		}
	}
	Core::SetThemeWallpapersSplitSetting();
}

} // namespace Window::Theme
