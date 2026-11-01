// This file is part of Shingo, a native Signal client.
#pragma once

#include "window/window_wallpaper.h"

namespace Window::Theme {

// A chat theme like Telegram's, named by its emoji: Telegram's pattern
// over a gradient, and outgoing bubbles of the same hue. Only on this
// computer.
struct ChatTheme {
	QString emoji;
	std::vector<QColor> wallpaper;
	int hue = 0;

	[[nodiscard]] Wallpaper background() const;
};

[[nodiscard]] const std::vector<ChatTheme> &ChatThemes();
[[nodiscard]] const ChatTheme *FindChatTheme(const QString &emoji);

// The emoji of a chat's own theme, empty for none.
[[nodiscard]] QString ChatThemeEmoji(const QString &conversationId);
void SetChatThemeEmoji(const QString &conversationId, const QString &emoji);

// The theme of chats without one of their own, like Signal's default
// chat color; empty for Telegram's colors.
[[nodiscard]] QString DefaultChatThemeEmoji();
void SetDefaultChatThemeEmoji(const QString &emoji);
// The theme a chat shows with `own`, its own or one being tried: that,
// else the default. Null for Telegram's colors.
[[nodiscard]] const ChatTheme *ChatThemeFor(const QString &own);

// Our bubbles in a themed chat, for day or night as it is now. The fill
// goes from `top` to `bottom` across the visible part of the chat.
struct BubbleColors {
	QColor top;
	QColor bottom;
	QColor shadow;
	QColor text;
	QColor date;
	QColor read; // The ticks of read messages.
	QColor name; // Names and quotes.
	QColor fileBg;
	QColor fileFg;
	QColor link;
};
[[nodiscard]] BubbleColors OutgoingBubbleColors(const ChatTheme &theme);

// The chat's wallpaper; its theme's colors don't change it, as Signal's
// chat color and wallpaper are apart.
[[nodiscard]] Wallpaper ChatBackgroundFor(const QString &conversationId);

// Themes once brought their wallpaper: chats that had one keep it as
// their own. Once, at startup.
void SplitThemeWallpapers();

} // namespace Window::Theme
