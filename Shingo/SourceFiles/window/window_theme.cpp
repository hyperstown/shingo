// This file is part of Shingo, a native Signal client.
#include "window/window_theme.h"

#include "base/event_filter.h"
#include "core/settings.h"
#include "window/window_chat_theme.h"
#include "ui/image/image_prepare.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/rp_widget.h"
#include "ui/widgets/shadow.h"
#include "ui/style/style_core_palette.h"
#include "ui/style/style_palette_colorizer.h"

#include <QtCore/QFile>
#include <QtGui/QPainter>
#include <QtGui/QGuiApplication>
#include <QtGui/QPalette>
#include <QtGui/QStyleHints>
#include "styles/style_history.h"

namespace Window::Theme {
namespace {

// Telegram's "Night" theme, recolored from its green accent to this one.
constexpr auto kNightPalette = ":/gui/night.tdesktop-palette";
// Its "Day" and "Tinted" themes, as they are.
constexpr auto kDayPalette = ":/gui/day.tdesktop-palette";
constexpr auto kTintedPalette = ":/gui/tinted.tdesktop-palette";
constexpr auto kNightBaseAccent = "3fc1b0";
constexpr auto kNightAccent = "a58ed2";
constexpr auto kDayBaseAccent = "40a7e3";
constexpr auto kTintedBaseAccent = "5288c1";

// The day background is Telegram's default four color gradient, the
// night one is the solid color of its Night theme.
constexpr auto kBackgroundSide = 64;

// Dusk's glows: where their middle is, in parts of the window, how far
// they reach, in parts of its height, how much they're squeezed across
// and down, and how strong they are.
struct Glow {
	double x = 0.;
	double y = 0.;
	double radius = 0.;
	double scaleX = 1.;
	double scaleY = 1.;
	double strength = 1.;
};
constexpr auto kDuskGlows = std::array{
	// The set sun along the left side.
	Glow{ .x = 0., .y = 0.5, .radius = 0.9, .scaleX = 0.55 },
	// Its fainter answer in the bottom right corner.
	Glow{ .x = 1., .y = 1., .radius = 0.65, .strength = 0.7 },
};

constexpr auto kBackdropCacheSize = 3;

// Card outlines are the text color this faint, dark on light themes and
// light on dark ones, like Signal's and Fluent's borders.
constexpr auto kCardOutlineOpacity = 0.1;

rpl::variable<bool> NightMode = false;
ColorTheme Current = ColorTheme::Light;

struct ThemeId {
	ColorTheme type = ColorTheme::Light;
	QStringView id;
};
constexpr auto kThemeIds = std::array{
	ThemeId{ ColorTheme::Light, u"light" },
	ThemeId{ ColorTheme::Dawn, u"dawn" },
	ThemeId{ ColorTheme::Dark, u"dark" },
	ThemeId{ ColorTheme::Dusk, u"dusk" },
	ThemeId{ ColorTheme::Classic, u"classic" },
	ThemeId{ ColorTheme::Day, u"day" },
	ThemeId{ ColorTheme::Tinted, u"tinted" },
	ThemeId{ ColorTheme::Night, u"night" },
};

[[nodiscard]] std::optional<ColorTheme> ThemeFromId(const QString &id) {
	for (const auto &[type, known] : kThemeIds) {
		if (known == id) {
			return type;
		}
	}
	return std::nullopt;
}

[[nodiscard]] QString IdOf(ColorTheme theme) {
	for (const auto &[type, id] : kThemeIds) {
		if (type == theme) {
			return id.toString();
		}
	}
	return QString();
}

[[nodiscard]] ColorTheme DayTheme() {
	const auto theme = ThemeFromId(Core::DayThemeSetting());
	return (theme && !IsNightTheme(*theme)) ? *theme : ColorTheme::Light;
}

[[nodiscard]] ColorTheme NightTheme() {
	const auto theme = ThemeFromId(Core::NightThemeSetting());
	return (theme && IsNightTheme(*theme)) ? *theme : ColorTheme::Dark;
}

// How the themes are made from Telegram's palettes: its accent recolored
// like tdesktop's accent variants, the greys turned to the theme's own,
// then the theme's exact colors over that.
struct Recipe {
	const char *base = nullptr;
	const char *baseAccent = nullptr;
	const char *accent = nullptr;
	// Colors less saturated than this are greys, given this hue and
	// saturation; -1 keeps them.
	double greyBelow = -1.;
	int greyHue = 0;
	double greySaturation = 0.;
	const char *overlay = nullptr;
};

[[nodiscard]] Recipe RecipeOf(ColorTheme theme) {
	switch (theme) {
	case ColorTheme::Light: return {
		.base = kDayPalette,
		.baseAccent = kDayBaseAccent,
		.accent = "2c6bed",
		.overlay = ":/gui/light.tdesktop-palette",
	};
	case ColorTheme::Dawn: return {
		.base = kDayPalette,
		.baseAccent = kDayBaseAccent,
		.accent = "d26a52",
		.greyBelow = 0.2,
		.greyHue = 18,
		.greySaturation = 0.3,
		.overlay = ":/gui/dawn.tdesktop-palette",
	};
	case ColorTheme::Dark: return {
		.base = kTintedPalette,
		.baseAccent = kTintedBaseAccent,
		.accent = "2c6bed",
		.greyBelow = 0.42,
		.overlay = ":/gui/dark.tdesktop-palette",
	};
	case ColorTheme::Dusk: return {
		.base = kTintedPalette,
		.baseAccent = kTintedBaseAccent,
		.accent = "e8826a",
		.greyBelow = 0.42,
		.greyHue = 340,
		.greySaturation = 0.16,
		.overlay = ":/gui/dusk.tdesktop-palette",
	};
	case ColorTheme::Day: return { .base = kDayPalette };
	case ColorTheme::Tinted: return { .base = kTintedPalette };
	case ColorTheme::Night: return {
		.base = kNightPalette,
		.baseAccent = kNightBaseAccent,
		.accent = kNightAccent,
	};
	case ColorTheme::Classic: break;
	}
	return {};
}

[[nodiscard]] style::colorizer::Color HsvFromHex(std::string_view hex) {
	auto result = style::colorizer::Color();
	style::ColorFromHex(hex).getHsv(
		&result.hue,
		&result.saturation,
		&result.value);
	return result;
}

// Mirrors ColorizerFrom() in tdesktop's window_themes_embedded.cpp: the
// day palette's accent recolored up to a lightness, the night ones' from
// one, keeping text on buttons readable.
[[nodiscard]] style::colorizer AccentColorizer(const Recipe &recipe) {
	auto result = style::colorizer();
	if (!recipe.accent) {
		return result;
	}
	result.hueThreshold = 15;
	if (recipe.base == kDayPalette) {
		result.lightnessMax = 160;
	} else {
		result.lightnessMin = 64;
	}
	result.was = HsvFromHex(recipe.baseAccent);
	result.now = HsvFromHex(recipe.accent);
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
	if (recipe.base == kNightPalette) {
		const auto contrast = Pair{ HsvFromHex("2da192"), HsvFromHex("282e33") };
		result.keepContrast.emplace(QLatin1String("activeButtonFg"), contrast);
	} else if (recipe.base == kTintedPalette) {
		const auto contrast = Pair{ HsvFromHex("2f6ea5"), HsvFromHex("17212b") };
		result.keepContrast.emplace(QLatin1String("activeButtonFg"), contrast);
	}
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
		const style::colorizer &colorizer,
		const Recipe &greys = {}) {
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
				auto color = QColor(r, g, b);
				auto hue = 0.f;
				auto saturation = 0.f;
				auto lightness = 0.f;
				color.getHslF(&hue, &saturation, &lightness);
				if (saturation < greys.greyBelow
					&& !colorizer.ignoreKeys.contains(key)) {
					color.setHslF(
						greys.greyHue / 360.,
						greys.greySaturation,
						lightness);
					r = color.red();
					g = color.green();
					b = color.blue();
				}
				style::colorize(key, r, g, b, colorizer);
				palette.setColor(key, r, g, b, a);
			}
		} else {
			palette.setColor(key, QLatin1String(value.constData(), value.size()));
		}
	}
}

// The "name: value;" lines of a palette, in order.
[[nodiscard]] std::vector<std::pair<QByteArray, QByteArray>> PaletteEntries(
		const QByteArray &content) {
	auto result = std::vector<std::pair<QByteArray, QByteArray>>();
	for (const auto &line : content.split('\n')) {
		const auto colon = line.indexOf(':');
		const auto semicolon = line.indexOf(';');
		if (colon > 0 && semicolon > colon) {
			result.emplace_back(
				line.left(colon).trimmed(),
				line.mid(colon + 1, semicolon - colon - 1).trimmed());
		}
	}
	return result;
}

// Telegram's palettes repeat their background in many keys instead of
// referring to it; those follow what the overlay makes of the key whose
// color they share, the first that does, if the new color is opaque.
[[nodiscard]] QByteArray FollowOverlay(
		const QByteArray &base,
		const QByteArray &overlay) {
	const auto entries = PaletteEntries(base);
	const auto changes = PaletteEntries(overlay);
	const auto valueIn = [](const auto &list, const QByteArray &name) {
		const auto i = ranges::find(list, name, [](const auto &entry) {
			return entry.first;
		});
		return (i != end(list)) ? i->second : QByteArray();
	};
	auto follow = base::flat_map<QByteArray, QByteArray>();
	for (const auto &[name, value] : changes) {
		const auto was = valueIn(entries, name);
		const auto opaque = (value.size() == 7)
			|| value.toLower().endsWith("ff");
		if (was.startsWith('#') && opaque && !follow.contains(was)) {
			follow.emplace(was, value);
		}
	}
	auto result = overlay;
	for (const auto &[name, value] : entries) {
		const auto i = follow.find(value);
		if (i != end(follow) && valueIn(changes, name).isEmpty()) {
			result += '\n' + name + ": " + i->second + ';';
		}
	}
	return result;
}

[[nodiscard]] QByteArray ReadResource(const char *path) {
	auto file = QFile(QString::fromLatin1(path));
	return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray();
}

void Apply(bool night) {
	const auto theme = night ? NightTheme() : DayTheme();
	const auto recipe = RecipeOf(theme);
	if (!recipe.base) {
		style::main_palette::reset();
	} else {
		const auto base = ReadResource(recipe.base);
		if (base.isEmpty()) {
			return;
		}
		const auto colorizer = AccentColorizer(recipe);
		auto palette = style::palette();
		LoadPalette(palette, base, colorizer, recipe);
		if (recipe.overlay) {
			const auto overlay = ReadResource(recipe.overlay);
			LoadPalette(palette, FollowOverlay(base, overlay), {});
		}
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
	return (theme == ColorTheme::Dark)
		|| (theme == ColorTheme::Dusk)
		|| (theme == ColorTheme::Tinted)
		|| (theme == ColorTheme::Night);
}

bool IsStandardTheme(ColorTheme theme) {
	return (theme == ColorTheme::Light)
		|| (theme == ColorTheme::Dawn)
		|| (theme == ColorTheme::Dark)
		|| (theme == ColorTheme::Dusk);
}

ColorTheme CurrentColorTheme() {
	return Current;
}

void ChooseColorTheme(ColorTheme theme) {
	const auto night = IsNightTheme(theme);
	if (night) {
		Core::SetNightThemeSetting(IdOf(theme));
	} else {
		Core::SetDayThemeSetting(IdOf(theme));
	}
	if (AutoNightMode() && night != SystemDarkMode()) {
		Core::SetAutoNightModeSetting(false);
	}
	Core::SetNightModeSetting(night);
	Apply(night);
}

// The solid backgrounds come from Telegram's theme files, Light's from
// Signal's surface-quaternary, the layer its white surfaces sit on.
QImage ChatBackground() {
	const auto size = QSize(kBackgroundSide, kBackgroundSide);
	const auto solid = [&](QColor color) {
		auto result = QImage(size, QImage::Format_ARGB32_Premultiplied);
		result.fill(color);
		return result;
	};
	switch (Current) {
	case ColorTheme::Light: return solid(QColor(0xe6, 0xe6, 0xe6));
	case ColorTheme::Dark: return solid(QColor(0x12, 0x12, 0x12));
	case ColorTheme::Dawn:
	case ColorTheme::Dusk: return BackdropImage(Current, size);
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

// Dawn is a peach to rose gradient, like a sunrise, and Dusk the night
// after: dark plum with the set sun's glow along the left side and a
// fainter one in the bottom right corner.
QImage BackdropImage(ColorTheme theme, QSize size) {
	if ((theme != ColorTheme::Dawn && theme != ColorTheme::Dusk)
		|| size.isEmpty()) {
		return QImage();
	}
	auto result = QImage(size, QImage::Format_ARGB32_Premultiplied);
	auto p = QPainter(&result);
	const auto rect = QRectF(QPointF(), QSizeF(size));
	if (theme == ColorTheme::Dawn) {
		auto gradient = QLinearGradient(
			rect.topLeft(),
			QPointF(rect.width() * 0.35, rect.height()));
		gradient.setColorAt(0., QColor(0xf6, 0xcc, 0xa8));
		gradient.setColorAt(0.55, QColor(0xf0, 0xb8, 0xa6));
		gradient.setColorAt(1., QColor(0xe6, 0xa0, 0xae));
		p.fillRect(rect, gradient);
		return result;
	}
	auto night = QLinearGradient(rect.topLeft(), rect.bottomLeft());
	night.setColorAt(0., QColor(0x1a, 0x12, 0x1c));
	night.setColorAt(1., QColor(0x22, 0x15, 0x1f));
	p.fillRect(rect, night);
	p.setRenderHint(QPainter::Antialiasing);
	for (const auto &glow : kDuskGlows) {
		const auto radius = rect.height() * glow.radius;
		auto gradient = QRadialGradient(QPointF(), radius);
		gradient.setColorAt(0., QColor(0xb4, 0x4e, 0x24, 0x80 * glow.strength));
		gradient.setColorAt(0.45, QColor(0x7a, 0x2c, 0x20, 0x3a * glow.strength));
		gradient.setColorAt(1., QColor(0x22, 0x15, 0x1f, 0x00));
		p.save();
		p.translate(rect.width() * glow.x, rect.height() * glow.y);
		p.scale(glow.scaleX, glow.scaleY);
		p.fillRect(QRectF(-radius, -radius, 2 * radius, 2 * radius), gradient);
		p.restore();
	}
	return result;
}

bool HasBackdrop() {
	return (Current == ColorTheme::Dawn) || (Current == ColorTheme::Dusk);
}

void PaintBackdrop(QPainter &p, not_null<QWidget*> widget, QRect clip) {
	struct Cache {
		ColorTheme theme = ColorTheme::Light;
		QSize size;
		QImage image;
	};
	static auto cache = std::vector<Cache>();
	const auto window = widget->window();
	const auto ratio = style::DevicePixelRatio();
	const auto size = window->size() * ratio;
	auto i = ranges::find_if(cache, [&](const Cache &entry) {
		return (entry.theme == Current) && (entry.size == size);
	});
	if (i == end(cache)) {
		// Each window has its own size; a few stay ready.
		if (cache.size() >= kBackdropCacheSize) {
			cache.erase(begin(cache));
		}
		cache.push_back({ Current, size, BackdropImage(Current, size) });
		i = end(cache) - 1;
	}
	const auto &image = i->image;
	const auto offset = widget->mapTo(window, QPoint());
	const auto source = QRect(
		(clip.topLeft() + offset) * ratio,
		clip.size() * ratio);
	p.drawImage(clip, image, source);
}

void FillPanel(
		QPainter &p,
		not_null<QWidget*> widget,
		QRect clip,
		const style::color &color) {
	if (HasBackdrop()) {
		PaintBackdrop(p, widget, clip);
	}
	p.fillRect(clip, color);
}

void PaintCardOutline(QPainter &p, QRect rect, int radius) {
	auto hq = PainterHighQualityEnabler(p);
	const auto line = float64(st::lineWidth);
	auto color = st::windowFg->c;
	color.setAlphaF(color.alphaF() * kCardOutlineOpacity);
	p.setPen(QPen(color, line));
	p.setBrush(Qt::NoBrush);
	const auto half = line / 2.;
	p.drawRoundedRect(
		QRectF(rect).marginsRemoved({ half, half, half, half }),
		radius - half,
		radius - half);
}

void FillRoundedPanel(
		QPainter &p,
		not_null<QWidget*> widget,
		QRect rect,
		int radius,
		const style::color &color) {
	if (rect.isEmpty()) {
		return;
	} else if (!HasBackdrop()) {
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(color);
		p.drawRoundedRect(QRectF(rect), radius, radius);
		return;
	}
	// The backdrop's part, cut round with smooth edges.
	const auto ratio = style::DevicePixelRatio();
	auto image = QImage(
		rect.size() * ratio,
		QImage::Format_ARGB32_Premultiplied);
	image.setDevicePixelRatio(ratio);
	image.fill(Qt::transparent);
	// The mask covers the whole image, so the corners go too.
	auto mask = QImage(image.size(), QImage::Format_ARGB32_Premultiplied);
	mask.setDevicePixelRatio(ratio);
	mask.fill(Qt::transparent);
	{
		auto q = QPainter(&mask);
		auto hq = PainterHighQualityEnabler(q);
		q.setPen(Qt::NoPen);
		q.setBrush(Qt::white);
		q.drawRoundedRect(QRectF(QPoint(), rect.size()), radius, radius);
	}
	{
		auto q = QPainter(&image);
		q.translate(-rect.topLeft());
		FillPanel(q, widget, rect, color);
		q.resetTransform();
		q.setCompositionMode(QPainter::CompositionMode_DestinationIn);
		q.drawImage(0, 0, mask);
	}
	p.drawImage(rect.topLeft(), image);
}

not_null<Ui::RpWidget*> CreateEdgeShadow(
		not_null<QWidget*> parent,
		EdgeShadowSide side) {
	const auto result = Ui::CreateChild<Ui::RpWidget>(parent.get());
	result->setAttribute(Qt::WA_TransparentForMouseEvents);
	const auto shadow = result->lifetime().make_state<Ui::BoxShadow>(
		st::historyComposeShadow);
	result->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(result);
		const auto size = result->size();
		// A box past the strip's side, long enough that its corners stay
		// out of sight. Its sides are as dark as a card's only with a
		// card's round corners: square ones blur away to almost nothing.
		const auto radius = st::historyComposeDockRadius;
		const auto far = 4 * (EdgeShadowExtent(side) + radius);
		const auto box = (side == EdgeShadowSide::Right)
			? QRect(-far, -far, far, size.height() + 2 * far)
			: QRect(-far, -far, size.width() + 2 * far, far);
		shadow->paint(p, box, radius);
	}, result->lifetime());
	return result;
}

int EdgeShadowExtent(EdgeShadowSide side) {
	const auto extend = Ui::BoxShadow::ExtendFor(st::historyComposeShadow);
	return (side == EdgeShadowSide::Right) ? extend.right() : extend.bottom();
}

} // namespace Window::Theme
