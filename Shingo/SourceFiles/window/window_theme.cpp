// This file is part of Shingo, a native Signal client.
#include "window/window_theme.h"

#include "base/event_filter.h"
#include "core/settings.h"
#include "window/window_chat_theme.h"
#include "ui/image/image_prepare.h"
#include "ui/style/style_core_palette.h"
#include "ui/style/style_palette_colorizer.h"

#include <QtCore/QFile>
#include <QtGui/QGuiApplication>
#include <QtGui/QPalette>
#include <QtGui/QStyleHints>

namespace Window::Theme {
namespace {

// Telegram's "Night" theme, recolored from its green accent to this one.
constexpr auto kNightPalette = ":/gui/night.tdesktop-palette";
// Its "Day" and "Tinted" themes, as they are.
constexpr auto kDayPalette = ":/gui/day.tdesktop-palette";
constexpr auto kTintedPalette = ":/gui/tinted.tdesktop-palette";
constexpr auto kNightBaseAccent = "3fc1b0";
constexpr auto kNightAccent = "a58ed2";

// The day background is Telegram's default four color gradient, the
// night one is the solid color of its Night theme.
constexpr auto kBackgroundSide = 64;

rpl::variable<bool> NightMode = false;
ColorTheme Current = ColorTheme::Classic;

[[nodiscard]] ColorTheme DayTheme() {
	return (Core::DayThemeSetting() == u"day"_q)
		? ColorTheme::Day
		: ColorTheme::Classic;
}

[[nodiscard]] ColorTheme NightTheme() {
	return (Core::NightThemeSetting() == u"tinted"_q)
		? ColorTheme::Tinted
		: ColorTheme::Night;
}

[[nodiscard]] style::colorizer::Color HsvFromHex(std::string_view hex) {
	auto result = style::colorizer::Color();
	style::ColorFromHex(hex).getHsv(
		&result.hue,
		&result.saturation,
		&result.value);
	return result;
}

// Mirrors ColorizerFrom() for EmbeddedType::NightGreen in tdesktop's
// window_themes_embedded.cpp.
[[nodiscard]] style::colorizer NightColorizer() {
	auto result = style::colorizer();
	result.hueThreshold = 15;
	result.lightnessMin = 64;
	result.was = HsvFromHex(kNightBaseAccent);
	result.now = HsvFromHex(kNightAccent);
	for (const auto key : {
		"boxTextFgGood",
		"boxTextFgError",
		"historyPeer1UserpicBg",
		"historyPeer2UserpicBg",
		"historyPeer3UserpicBg",
		"historyPeer4UserpicBg",
		"historyPeer5UserpicBg",
		"historyPeer6UserpicBg",
		"historyPeer7UserpicBg",
		"historyPeer8UserpicBg",
		"historyPeer1NameFg",
		"historyPeer2NameFg",
		"historyPeer3NameFg",
		"historyPeer4NameFg",
		"historyPeer5NameFg",
		"historyPeer6NameFg",
		"historyPeer7NameFg",
		"historyPeer8NameFg",
	}) {
		result.ignoreKeys.emplace(QLatin1String(key));
	}
	using Pair = std::pair<style::colorizer::Color, style::colorizer::Color>;
	const auto contrast = Pair{ HsvFromHex("2da192"), HsvFromHex("282e33") };
	result.keepContrast.emplace(QLatin1String("activeButtonFg"), contrast);
	return result;
}

[[nodiscard]] uchar HexByte(char high, char low, bool &error) {
	const auto digit = [&](char c) {
		if (c >= '0' && c <= '9') {
			return c - '0';
		} else if (c >= 'a' && c <= 'f') {
			return c - 'a' + 10;
		} else if (c >= 'A' && c <= 'F') {
			return c - 'A' + 10;
		}
		error = true;
		return 0;
	};
	return uchar(digit(high) * 16 + digit(low));
}

// Lines look like "name: #rrggbb[aa]; // comment" or "name: otherName;".
void LoadPalette(
		style::palette &palette,
		const QByteArray &content,
		const style::colorizer &colorizer) {
	for (const auto &line : content.split('\n')) {
		const auto colon = line.indexOf(':');
		const auto semicolon = line.indexOf(';');
		if (colon <= 0 || semicolon <= colon) {
			continue;
		}
		const auto name = line.left(colon).trimmed();
		const auto value = line.mid(colon + 1, semicolon - colon - 1).trimmed();
		const auto key = QLatin1String(name.constData(), name.size());
		if (value.startsWith('#') && (value.size() == 7 || value.size() == 9)) {
			auto error = false;
			auto r = HexByte(value[1], value[2], error);
			auto g = HexByte(value[3], value[4], error);
			auto b = HexByte(value[5], value[6], error);
			const auto a = (value.size() == 9)
				? HexByte(value[7], value[8], error)
				: uchar(255);
			if (!error) {
				style::colorize(key, r, g, b, colorizer);
				palette.setColor(key, r, g, b, a);
			}
		} else {
			palette.setColor(key, QLatin1String(value.constData(), value.size()));
		}
	}
}

void Apply(bool night) {
	const auto theme = night ? NightTheme() : DayTheme();
	if (theme == ColorTheme::Classic) {
		style::main_palette::reset();
	} else {
		const auto path = (theme == ColorTheme::Day)
			? kDayPalette
			: (theme == ColorTheme::Tinted)
			? kTintedPalette
			: kNightPalette;
		auto file = QFile(QString::fromLatin1(path));
		if (!file.open(QIODevice::ReadOnly)) {
			return;
		}
		const auto colorizer = (theme == ColorTheme::Night)
			? NightColorizer()
			: style::colorizer();
		auto palette = style::palette();
		LoadPalette(palette, file.readAll(), colorizer);
		palette.finalize(colorizer);
		style::main_palette::apply(palette);
	}
	Current = theme;
	NightMode = night;
	style::NotifyPaletteChanged();
}

// Like Telegram's `Background::start`: the color scheme when Qt knows
// it, otherwise whether the desktop's palette has light text on dark.
[[nodiscard]] bool SystemDarkMode() {
	switch (QGuiApplication::styleHints()->colorScheme()) {
	case Qt::ColorScheme::Dark:
		return true;
	case Qt::ColorScheme::Light:
		return false;
	case Qt::ColorScheme::Unknown:
		break;
	}
	const auto palette = QGuiApplication::palette();
	return palette.windowText().color().lightness()
		> palette.window().color().lightness();
}

void FollowSystem() {
	if (!Core::AutoNightModeSetting()) {
		return;
	}
	const auto night = SystemDarkMode();
	if (night != NightMode.current()) {
		Apply(night);
	}
}

} // namespace

void Start() {
	SplitThemeWallpapers();
	Apply(Core::AutoNightModeSetting()
		? SystemDarkMode()
		: Core::NightModeSetting());
	QObject::connect(
		QGuiApplication::styleHints(),
		&QStyleHints::colorSchemeChanged,
		qApp,
		FollowSystem);
	base::install_event_filter(qApp, [](not_null<QEvent*> e) {
		if (e->type() == QEvent::ApplicationPaletteChange) {
			FollowSystem();
		}
		return base::EventFilterResult::Continue;
	});
}

bool IsNightMode() {
	return NightMode.current();
}

rpl::producer<bool> IsNightModeValue() {
	return NightMode.value();
}

void SetNightMode(bool night) {
	if (NightMode.current() == night || AutoNightMode()) {
		return;
	}
	Core::SetNightModeSetting(night);
	Apply(night);
}

bool AutoNightMode() {
	return Core::AutoNightModeSetting();
}

void SetAutoNightMode(bool enabled) {
	if (!enabled) {
		// What the desktop chose stays until switched by hand.
		Core::SetNightModeSetting(IsNightMode());
	}
	Core::SetAutoNightModeSetting(enabled);
	FollowSystem();
}

bool IsNightTheme(ColorTheme theme) {
	return (theme == ColorTheme::Tinted) || (theme == ColorTheme::Night);
}

ColorTheme CurrentColorTheme() {
	return Current;
}

void ChooseColorTheme(ColorTheme theme) {
	const auto night = IsNightTheme(theme);
	if (night) {
		Core::SetNightThemeSetting((theme == ColorTheme::Tinted)
			? u"tinted"_q
			: u"night"_q);
	} else {
		Core::SetDayThemeSetting((theme == ColorTheme::Day)
			? u"day"_q
			: u"classic"_q);
	}
	if (AutoNightMode() && night != SystemDarkMode()) {
		Core::SetAutoNightModeSetting(false);
	}
	Core::SetNightModeSetting(night);
	Apply(night);
}

// The solid backgrounds come from Telegram's theme files.
QImage ChatBackground() {
	const auto size = QSize(kBackgroundSide, kBackgroundSide);
	const auto solid = [&](QColor color) {
		auto result = QImage(size, QImage::Format_ARGB32_Premultiplied);
		result.fill(color);
		return result;
	};
	switch (Current) {
	case ColorTheme::Classic: break;
	case ColorTheme::Day: return solid(QColor(0x74, 0xb4, 0xe0));
	case ColorTheme::Tinted: return solid(QColor(0x0e, 0x16, 0x21));
	case ColorTheme::Night: return solid(QColor(0x18, 0x19, 0x1d));
	}
	return Images::GenerateGradient(size, {
		QColor(0xdb, 0xdd, 0xbb),
		QColor(0x6b, 0xa5, 0x87),
		QColor(0xd5, 0xd8, 0x8d),
		QColor(0x88, 0xb8, 0x84),
	});
}

} // namespace Window::Theme
