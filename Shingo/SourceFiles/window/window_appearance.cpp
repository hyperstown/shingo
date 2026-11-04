// This file is part of Shingo, a native Signal client.
#include "window/window_appearance.h"

#include "core/settings.h"
#include "history/history_choose_theme.h"
#include "window/window_chat_theme.h"
#include "window/window_theme.h"
#include "ui/layers/generic_box.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/style/style_core_scale.h"
#include "ui/widgets/continuous_sliders.h"
#include "ui/widgets/discrete_sliders.h"
#include "ui/widgets/labels.h"
#include "styles/palette.h"
#include "styles/style_history.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

namespace Window {
namespace {

using Theme::ColorTheme;

// What a theme's card shows: Shingo's own in their colors, Telegram's
// from its EmbeddedThemes(), Night with the accent Shingo gives it.
struct ThemeCard {
	ColorTheme type = ColorTheme::Classic;
	QString name;
	QColor background;
	QColor sent;
	QColor received;
	QColor radioInactive;
	QColor radioActive;
};

[[nodiscard]] std::vector<ThemeCard> ThemeCardsList(bool standard) {
	const auto color = [](uint32 rgb) {
		return QColor((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF);
	};
	if (standard) {
		return {
			{
				ColorTheme::Light,
				u"Light"_q,
				color(0xf0f0f0),
				color(0x2267f5),
				color(0xffffff),
				color(0xb9b9b9),
				color(0x2c6bed),
			},
			{
				ColorTheme::Dawn,
				u"Dawn"_q,
				color(0xf0b8a6),
				color(0xd26a52),
				color(0xfff8f3),
				color(0xfff8f3),
				color(0xd26a52),
			},
			{
				ColorTheme::Dark,
				u"Dark"_q,
				color(0x121212),
				color(0x2267f5),
				color(0x323232),
				color(0x5e5e5e),
				color(0x2c6bed),
			},
			{
				ColorTheme::Ember,
				u"Ember"_q,
				color(0x141a23),
				color(0x2f6a96),
				color(0x1b2838),
				color(0x8f98a0),
				color(0x66c0f4),
			},
		};
	}
	return {
		{
			ColorTheme::Classic,
			u"Classic"_q,
			color(0x9bd494),
			color(0xeaffdc),
			color(0xffffff),
			color(0xeaffdc),
			color(0xffffff),
		},
		{
			ColorTheme::Day,
			u"Day"_q,
			color(0x7ec4ea),
			color(0xd7f0ff),
			color(0xffffff),
			color(0xd7f0ff),
			color(0xffffff),
		},
		{
			ColorTheme::Tinted,
			u"Tinted"_q,
			color(0x485761),
			color(0x5ca7d4),
			color(0x6b808d),
			color(0x6b808d),
			color(0x5ca7d4),
		},
		{
			ColorTheme::Night,
			u"Night"_q,
			color(0x485761),
			color(0x6b808d),
			color(0x6b808d),
			color(0x6b808d),
			color(0xa58ed2),
		},
	};
}

class ThemeCards final : public Ui::RpWidget {
public:
	explicit ThemeCards(QWidget *parent);

	// Shingo's own themes, or Telegram's.
	void setStandard(bool standard);

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	[[nodiscard]] QRect cardRect(int index) const;
	[[nodiscard]] int cardAt(QPoint position) const;
	void paintCard(QPainter &p, const ThemeCard &card, QRect rect);

	std::vector<ThemeCard> _cards;
	int _over = -1;
	int _pressed = -1;

};

ThemeCards::ThemeCards(QWidget *parent)
: RpWidget(parent)
, _cards(ThemeCardsList(true)) {
	setMouseTracking(true);
	style::PaletteChanged(
	) | rpl::on_next([=] {
		update();
	}, lifetime());
}

void ThemeCards::setStandard(bool standard) {
	_cards = ThemeCardsList(standard);
	_over = _pressed = -1;
	update();
}

int ThemeCards::resizeGetHeight(int newWidth) {
	return st::settingsThemesTopSkip
		+ st::settingsThemeNameTop
		+ st::normalFont->height
		+ st::settingsThemesBottomSkip;
}

QRect ThemeCards::cardRect(int index) const {
	const auto size = st::settingsThemePreviewSize;
	const auto left = st::settingsThemesPadding;
	const auto count = int(_cards.size());
	const auto skip = (width() - 2 * left - count * size.width())
		/ std::max(count - 1, 1);
	return QRect(
		QPoint(
			left + index * (size.width() + skip),
			st::settingsThemesTopSkip),
		size);
}

int ThemeCards::cardAt(QPoint position) const {
	for (auto i = 0; i != int(_cards.size()); ++i) {
		const auto rect = cardRect(i);
		const auto full = QRect(
			rect.topLeft(),
			QSize(
				rect.width(),
				st::settingsThemeNameTop + st::normalFont->height));
		if (full.contains(position)) {
			return i;
		}
	}
	return -1;
}

void ThemeCards::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	for (auto i = 0; i != int(_cards.size()); ++i) {
		paintCard(p, _cards[i], cardRect(i));
	}
}

void ThemeCards::paintCard(QPainter &p, const ThemeCard &card, QRect rect) {
	auto hq = PainterHighQualityEnabler(p);
	const auto chosen = (card.type == Theme::CurrentColorTheme());
	p.setPen(Qt::NoPen);
	p.setBrush(card.background);
	const auto radius = st::roundRadiusLarge;
	const auto ratio = style::DevicePixelRatio();
	auto backdrop = Theme::BackdropImage(card.type, rect.size() * ratio);
	if (!backdrop.isNull()) {
		backdrop.setDevicePixelRatio(ratio);
		p.setBrush(QBrush(backdrop));
		p.setBrushOrigin(rect.topLeft());
	}
	p.drawRoundedRect(rect, radius, radius);
	p.setBrushOrigin(QPoint());

	const auto &bubble = st::settingsThemeBubbleSize;
	const auto &position = st::settingsThemeBubblePosition;
	const auto bubbleRadius = st::settingsThemeBubbleRadius;
	const auto received = QRect(rect.topLeft() + position, bubble);
	const auto sent = QRect(
		QPoint(
			rect.x() + rect.width() - position.x() - bubble.width(),
			received.y() + bubble.height() + st::settingsThemeBubbleSkip),
		bubble);
	p.setBrush(card.received);
	p.drawRoundedRect(received, bubbleRadius, bubbleRadius);
	p.setBrush(card.sent);
	p.drawRoundedRect(sent, bubbleRadius, bubbleRadius);

	// Telegram's radio button at the bottom of the card.
	const auto &radio = st::defaultRadio;
	const auto diameter = radio.diameter;
	const auto check = QRect(
		rect.x() + (rect.width() - diameter) / 2,
		rect.y() + rect.height() - st::settingsThemeRadioBottom - diameter,
		diameter,
		diameter);
	auto pen = QPen(chosen ? card.radioActive : card.radioInactive);
	pen.setWidth(radio.thickness);
	p.setPen(pen);
	p.setBrush(Qt::NoBrush);
	const auto half = radio.thickness / 2.;
	p.drawEllipse(QRectF(check).marginsRemoved({ half, half, half, half }));
	if (chosen) {
		const auto skip = radio.skip / 10.;
		p.setPen(Qt::NoPen);
		p.setBrush(card.radioActive);
		p.drawEllipse(QRectF(check).marginsRemoved(
			{ skip, skip, skip, skip }));
	}
	if (chosen || (_over >= 0 && &_cards[_over] == &card)) {
		auto outline = QPen(st::activeLineFg);
		outline.setWidth(st::settingsThemeOutlineWidth);
		p.setPen(outline);
		p.setBrush(Qt::NoBrush);
		const auto add = st::settingsThemeOutlineWidth;
		p.drawRoundedRect(
			rect.marginsAdded({ add, add, add, add }),
			radius + add,
			radius + add);
	}

	p.setFont(st::normalFont);
	p.setPen(chosen ? st::windowActiveTextFg : st::windowSubTextFg);
	p.drawText(
		QRect(
			rect.x(),
			rect.y() + st::settingsThemeNameTop,
			rect.width(),
			st::normalFont->height),
		card.name,
		style::al_top);
}

void ThemeCards::mouseMoveEvent(QMouseEvent *e) {
	const auto over = cardAt(e->pos());
	if (_over != over) {
		_over = over;
		setCursor((over >= 0) ? style::cur_pointer : style::cur_default);
		update();
	}
}

void ThemeCards::mousePressEvent(QMouseEvent *e) {
	if (e->button() == Qt::LeftButton) {
		_pressed = cardAt(e->pos());
	}
}

void ThemeCards::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, -1);
	if (e->button() == Qt::LeftButton
		&& pressed >= 0
		&& pressed == cardAt(e->pos())) {
		Theme::ChooseColorTheme(_cards[pressed].type);
	}
}

void ThemeCards::leaveEventHook(QEvent *e) {
	if (_over >= 0) {
		_over = -1;
		setCursor(style::cur_default);
		update();
	}
}

// The themes under two tabs, like Telegram's tabs: Shingo's own and
// Telegram's, opening on the one with the theme shown.
class ThemePicker final : public Ui::RpWidget {
public:
	explicit ThemePicker(QWidget *parent);

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;

private:
	const not_null<Ui::SettingsSlider*> _tabs;
	const not_null<ThemeCards*> _cards;

};

ThemePicker::ThemePicker(QWidget *parent)
: RpWidget(parent)
, _tabs(Ui::CreateChild<Ui::SettingsSlider>(this, st::settingsThemeTabs))
, _cards(Ui::CreateChild<ThemeCards>(this)) {
	_tabs->setSections({ u"Standard"_q, u"Telegram-like"_q });
	const auto standard = Theme::IsStandardTheme(Theme::CurrentColorTheme());
	_tabs->setActiveSectionFast(standard ? 0 : 1);
	_cards->setStandard(standard);
	_tabs->sectionActivated(
	) | rpl::on_next([=](int section) {
		_cards->setStandard(section == 0);
	}, lifetime());
}

int ThemePicker::resizeGetHeight(int newWidth) {
	const auto &padding = st::settingsThemeTabsPadding;
	_tabs->resizeToWidth(newWidth - padding.left() - padding.right());
	_tabs->moveToLeft(padding.left(), padding.top(), newWidth);
	const auto top = padding.top() + _tabs->height() + padding.bottom();
	_cards->resizeToWidth(newWidth);
	_cards->moveToLeft(0, top, newWidth);
	return top + _cards->height();
}

void ThemePicker::paintEvent(QPaintEvent *e) {
	const auto bottom = _tabs->y() + _tabs->height();
	QPainter(this).fillRect(
		0,
		bottom - st::lineWidth,
		width(),
		st::lineWidth,
		st::shadowFg);
}

// Telegram's chat themes as cards over the default wallpaper, the first
// with its own colors.
class ChatColorGrid final : public Ui::RpWidget {
public:
	ChatColorGrid(QWidget *parent, Fn<void(QString)> chosen);

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	struct Entry {
		QString emoji;
		QImage preview;
	};
	[[nodiscard]] int columns(int width) const;
	[[nodiscard]] QRect tileRect(int index) const;
	[[nodiscard]] int tileAt(QPoint position) const;
	void preparePreviews();

	const Fn<void(QString)> _chosen;
	const QString _current;
	std::vector<Entry> _entries;
	int _pressed = -1;

};

ChatColorGrid::ChatColorGrid(QWidget *parent, Fn<void(QString)> chosen)
: RpWidget(parent)
, _chosen(std::move(chosen))
, _current(Theme::DefaultChatThemeEmoji()) {
	_entries.push_back({});
	for (const auto &theme : Theme::ChatThemes()) {
		_entries.push_back({ .emoji = theme.emoji });
	}
	preparePreviews();
	setMouseTracking(true);
	style::PaletteChanged(
	) | rpl::on_next([=] {
		preparePreviews();
		update();
	}, lifetime());
}

void ChatColorGrid::preparePreviews() {
	for (auto &entry : _entries) {
		entry.preview = History::ChatColorPreview(
			Theme::FindChatTheme(entry.emoji),
			Theme::Wallpaper());
	}
}

int ChatColorGrid::columns(int width) const {
	const auto size = st::chatThemePreviewSize;
	const auto available = width - 2 * st::settingsThemesPadding;
	return std::max(
		(available + st::chatThemeEntrySkip)
			/ (size.width() + st::chatThemeEntrySkip),
		1);
}

QRect ChatColorGrid::tileRect(int index) const {
	const auto size = st::chatThemePreviewSize;
	const auto count = columns(width());
	const auto row = index / count;
	const auto column = index % count;
	const auto skip = st::chatThemeEntrySkip;
	const auto full = count * size.width() + (count - 1) * skip;
	const auto left = (width() - full) / 2;
	return QRect(
		QPoint(
			left + column * (size.width() + skip),
			st::settingsThemesTopSkip + row * (size.height() + skip)),
		size);
}

int ChatColorGrid::tileAt(QPoint position) const {
	for (auto i = 0; i != int(_entries.size()); ++i) {
		if (tileRect(i).contains(position)) {
			return i;
		}
	}
	return -1;
}

int ChatColorGrid::resizeGetHeight(int newWidth) {
	const auto count = columns(newWidth);
	const auto rows = (int(_entries.size()) + count - 1) / count;
	const auto size = st::chatThemePreviewSize;
	return st::settingsThemesTopSkip
		+ rows * size.height()
		+ (rows - 1) * st::chatThemeEntrySkip
		+ st::settingsThemesBottomSkip;
}

void ChatColorGrid::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	for (auto i = 0; i != int(_entries.size()); ++i) {
		const auto &entry = _entries[i];
		const auto rect = tileRect(i);
		p.drawImage(rect.topLeft(), entry.preview);
		if (entry.emoji == _current) {
			auto hq = PainterHighQualityEnabler(p);
			const auto width = st::chatThemeChosenWidth;
			auto pen = st::activeLineFg->p;
			pen.setWidth(width);
			p.setPen(pen);
			p.setBrush(Qt::NoBrush);
			const auto add = st::lineWidth + width;
			p.drawRoundedRect(
				rect.marginsAdded({ add, add, add, add }),
				st::roundRadiusLarge + add,
				st::roundRadiusLarge + add);
		}
	}
}

void ChatColorGrid::mouseMoveEvent(QMouseEvent *e) {
	setCursor((tileAt(e->pos()) >= 0)
		? style::cur_pointer
		: style::cur_default);
}

void ChatColorGrid::mousePressEvent(QMouseEvent *e) {
	if (e->button() == Qt::LeftButton) {
		_pressed = tileAt(e->pos());
	}
}

void ChatColorGrid::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, -1);
	if (e->button() == Qt::LeftButton
		&& pressed >= 0
		&& pressed == tileAt(e->pos())) {
		_chosen(_entries[pressed].emoji);
	}
}

void ChatColorGrid::leaveEventHook(QEvent *e) {
	setCursor(style::cur_default);
}

} // namespace

void AddChatColorSwatch(not_null<Ui::RpWidget*> button, int right) {
	const auto swatch = Ui::CreateChild<Ui::RpWidget>(button.get());
	swatch->setAttribute(Qt::WA_TransparentForMouseEvents);
	swatch->resize(st::settingsChatColorSwatch);
	swatch->show();
	button->sizeValue(
	) | rpl::on_next([=](QSize size) {
		swatch->moveToRight(
			right,
			(size.height() - swatch->height()) / 2,
			size.width());
	}, swatch->lifetime());
	swatch->paintRequest(
	) | rpl::on_next([=] {
		const auto theme = Theme::FindChatTheme(Theme::DefaultChatThemeEmoji());
		if (!theme) {
			return;
		}
		auto p = QPainter(swatch);
		auto hq = PainterHighQualityEnabler(p);
		const auto rect = swatch->rect();
		const auto colors = Theme::OutgoingBubbleColors(*theme);
		auto gradient = QLinearGradient(rect.topLeft(), rect.bottomLeft());
		gradient.setColorAt(0., colors.top);
		gradient.setColorAt(1., colors.bottom);
		p.setPen(Qt::NoPen);
		p.setBrush(gradient);
		const auto radius = rect.height() / 2.;
		p.drawRoundedRect(rect, radius, radius);
	}, swatch->lifetime());
	rpl::merge(
		Core::SettingsChanges(),
		style::PaletteChanged()
	) | rpl::on_next([=] {
		swatch->update();
	}, swatch->lifetime());
}

object_ptr<Ui::RpWidget> CreateThemeCards(not_null<QWidget*> parent) {
	return object_ptr<ThemePicker>(parent);
}

void DefaultChatColorBox(not_null<Ui::GenericBox*> box) {
	box->setTitle(rpl::single(u"Default chat color"_q));
	box->setWidth(st::settingsBoxWidth);
	box->addRow(
		object_ptr<ChatColorGrid>(box, [=](const QString &emoji) {
			Theme::SetDefaultChatThemeEmoji(emoji);
			box->closeBox();
		}),
		style::margins());
	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

object_ptr<Ui::RpWidget> CreateScaleSlider(
		not_null<QWidget*> parent,
		Fn<void(int scale)> chosen) {
	auto result = object_ptr<Ui::RpWidget>(parent);
	const auto raw = result.data();
	const auto slider = Ui::CreateChild<Ui::MediaSlider>(
		raw,
		st::settingsScale);
	const auto label = Ui::CreateChild<Ui::FlatLabel>(
		raw,
		st::settingsScaleLabel);

	// Telegram's values: from the smallest scale to the largest the
	// screen allows, by five percent.
	const auto ratio = style::DevicePixelRatio();
	const auto step = 5;
	auto values = std::vector<int>();
	for (auto i = style::kScaleMin; i < style::MaxScaleForRatio(ratio);
			i += step) {
		values.push_back(i);
	}
	values.push_back(style::MaxScaleForRatio(ratio));
	const auto updateLabel = [=](int scale) {
		label->setText(QString::number(scale * ratio) + '%');
	};
	updateLabel(style::Scale());
	slider->setPseudoDiscrete(
		int(values.size()),
		[=](int index) { return values[index]; },
		style::Scale(),
		updateLabel,
		[=](int scale) { chosen(scale); });

	const auto labelWidth = st::settingsScaleLabel.style.font->width(
		u"300%"_q);
	const auto height = std::max(
		st::settingsScale.seekSize.height(),
		label->height());
	raw->resize(raw->width(), height);
	raw->widthValue(
	) | rpl::on_next([=](int width) {
		const auto skip = st::settingsScaleLabelSkip;
		slider->resize(
			std::max(width - labelWidth - skip, 1),
			st::settingsScale.seekSize.height());
		slider->moveToLeft(0, (height - slider->height()) / 2);
		label->resizeToWidth(labelWidth);
		label->moveToLeft(
			width - labelWidth,
			(height - label->height()) / 2);
	}, raw->lifetime());
	return result;
}

} // namespace Window
