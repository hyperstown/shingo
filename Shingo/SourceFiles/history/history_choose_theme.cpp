// This file is part of Shingo, a native Signal client.
#include "history/history_choose_theme.h"

#include "window/window_chat_theme.h"
#include "ui/emoji_config.h"
#include "ui/masked_image.h"
#include "ui/widgets/buttons.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include <QtGui/QPainterPath>
#include <QtWidgets/QApplication>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_history.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"

namespace History {
namespace {

// What the card without a theme shows, from Telegram.
const auto kNoThemeEmoji = QString::fromUtf8("\xE2\x9D\x8C"); // Cross mark.

[[nodiscard]] QImage GeneratePreview(const Window::Theme::ChatTheme *theme) {
	const auto size = st::chatThemePreviewSize;
	const auto ratio = style::DevicePixelRatio();
	auto result = QImage();
	if (theme) {
		result = Window::Theme::PrepareWallpaperPreview(
			theme->background(),
			size);
		const auto colors = Window::Theme::OutgoingBubbleColors(*theme);
		const auto &bubble = st::chatThemeBubbleSize;
		const auto &position = st::chatThemeBubblePosition;
		const auto sent = QRect(
			QPoint(size.width() - bubble.width() - position.x(), position.y()),
			bubble);
		const auto received = QRect(
			position.x(),
			sent.y() + sent.height() + st::chatThemeBubbleSkip,
			bubble.width(),
			bubble.height());
		const auto radius = st::chatThemeBubbleRadius;
		auto p = QPainter(&result);
		auto hq = PainterHighQualityEnabler(p);
		auto gradient = QLinearGradient(sent.topLeft(), sent.bottomLeft());
		gradient.setColorAt(0., colors.top);
		gradient.setColorAt(1., colors.bottom);
		p.setPen(Qt::NoPen);
		p.setBrush(gradient);
		p.drawRoundedRect(sent, radius, radius);
		p.setBrush(st::msgInBg);
		p.drawRoundedRect(received, radius, radius);
	} else {
		result = QImage(size * ratio, QImage::Format_ARGB32_Premultiplied);
		result.setDevicePixelRatio(ratio);
		result.fill(st::windowBgOver->c);
		auto p = QPainter(&result);
		const auto top = st::chatThemeEmptyPreviewTop;
		p.setPen(st::menuIconFg);
		p.setFont(st::semiboldFont);
		p.drawText(
			QRect(0, top, size.width(), size.height() - top),
			u"No Theme"_q,
			style::al_top);
	}
	auto shape = QPainterPath();
	shape.addRoundedRect(
		QRectF(QPointF(), QSizeF(size)),
		st::roundRadiusLarge,
		st::roundRadiusLarge);
	return Ui::MaskedImage(std::move(result), shape);
}

} // namespace

ChooseTheme::ChooseTheme(QWidget *parent, const QString &applied)
: RpWidget(parent)
, _applied(applied)
, _chosen(applied)
, _list(Ui::CreateChild<Ui::RpWidget>(this))
, _cards(Ui::CreateChild<Ui::RpWidget>(_list.get()))
, _close(Ui::CreateChild<Ui::IconButton>(this, st::boxTitleClose))
, _apply(Ui::CreateChild<Ui::RoundButton>(
	this,
	rpl::single(u"Apply Theme"_q),
	st::defaultLightButton))
, _wallpaper(Ui::CreateChild<Ui::RoundButton>(
	this,
	rpl::single(u"Change Wallpaper"_q),
	st::defaultLightButton)) {
	_entries.push_back({});
	for (const auto &theme : Window::Theme::ChatThemes()) {
		_entries.push_back({ .emoji = theme.emoji });
	}
	preparePreviews();
	style::PaletteChanged(
	) | rpl::on_next([=] {
		preparePreviews();
		update();
		_cards->update();
	}, lifetime());

	_close->setClickedCallback([=] {
		_closeRequests.fire({});
	});
	setupList();
	setupButtons();
	setFocusPolicy(Qt::StrongFocus);
}

void ChooseTheme::preparePreviews() {
	for (auto &entry : _entries) {
		entry.preview = GeneratePreview(
			Window::Theme::FindChatTheme(entry.emoji));
	}
}

void ChooseTheme::setupList() {
	const auto &margin = st::chatThemeEntryMargin;
	const auto size = st::chatThemePreviewSize;
	auto left = margin.left();
	for (auto &entry : _entries) {
		entry.geometry = QRect(QPoint(left, margin.top()), size);
		left += size.width() + st::chatThemeEntrySkip;
	}
	_cards->resize(
		left - st::chatThemeEntrySkip + margin.right(),
		margin.top() + size.height() + margin.bottom());
	_list->resize(width(), _cards->height());
	_cards->setMouseTracking(true);

	_cards->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = QPainter(_cards);
		for (const auto &entry : _entries) {
			if (entry.geometry.intersects(clip)) {
				paintEntry(p, entry);
			}
		}
	}, _cards->lifetime());

	_cards->events(
	) | rpl::on_next([=](not_null<QEvent*> e) {
		const auto type = e->type();
		if (type == QEvent::MouseMove) {
			const auto mouse = static_cast<QMouseEvent*>(e.get());
			const auto overflow = (_cards->width() > _list->width());
			if (overflow
				&& _pressPosition
				&& ((mouse->globalPosition().toPoint() - *_pressPosition)
					.manhattanLength() >= QApplication::startDragDistance())) {
				_dragStart = base::take(_pressPosition);
				_dragStartLeft = _cards->x();
			}
			if (_dragStart) {
				scrollTo(_dragStartLeft
					+ mouse->globalPosition().toPoint().x()
					- _dragStart->x());
			} else {
				_cards->setCursor(entryAt(mouse->pos())
					? style::cur_pointer
					: style::cur_default);
			}
		} else if (type == QEvent::MouseButtonPress) {
			const auto mouse = static_cast<QMouseEvent*>(e.get());
			if (mouse->button() == Qt::LeftButton) {
				_pressPosition = mouse->globalPosition().toPoint();
				const auto entry = entryAt(mouse->pos());
				_pressedEntry = (entry != nullptr);
				_pressed = entry ? entry->emoji : QString();
			}
		} else if (type == QEvent::MouseButtonRelease) {
			const auto mouse = static_cast<QMouseEvent*>(e.get());
			const auto dragged = _dragStart.has_value();
			_pressPosition = _dragStart = std::nullopt;
			const auto entry = entryAt(mouse->pos());
			if (!dragged
				&& _pressedEntry
				&& entry
				&& entry->emoji == _pressed) {
				_chosen = entry->emoji;
				_cards->update();
			}
			_pressedEntry = false;
		} else if (type == QEvent::Wheel) {
			const auto wheel = static_cast<QWheelEvent*>(e.get());
			const auto delta = wheel->pixelDelta().isNull()
				? wheel->angleDelta()
				: wheel->pixelDelta();
			scrollTo(_cards->x() + (delta.x() ? delta.x() : delta.y()));
		}
	}, _cards->lifetime());

	widthValue(
	) | rpl::on_next([=](int width) {
		_list->resize(width, _cards->height());
		const auto i = ranges::find(_entries, _applied, &Entry::emoji);
		scrollTo(width / 2 - i->geometry.center().x());
	}, _list->lifetime());
}

void ChooseTheme::scrollTo(int left) {
	const auto skip = _list->width() - _cards->width();
	_cards->move((skip >= 0) ? (skip / 2) : std::clamp(left, skip, 0), 0);
}

auto ChooseTheme::entryAt(QPoint position) -> Entry* {
	const auto i = ranges::find_if(_entries, [&](const Entry &entry) {
		return entry.geometry.contains(position);
	});
	return (i != end(_entries)) ? &*i : nullptr;
}

void ChooseTheme::setupButtons() {
	_apply->setClickedCallback([=] {
		_applyRequests.fire_copy(_chosen.current());
	});
	rpl::combine(
		widthValue(),
		_chosen.value()
	) | rpl::on_next([=](int width, const QString &chosen) {
		const auto changed = (chosen != _applied);
		_apply->setVisible(changed);
		_wallpaper->setVisible(!changed);
		const auto shown = changed ? _apply : _wallpaper;
		shown->moveToLeft(
			(width - shown->width()) / 2,
			_list->y() + _list->height());
	}, lifetime());
}

void ChooseTheme::paintEntry(QPainter &p, const Entry &entry) {
	const auto &geometry = entry.geometry;
	p.drawImage(geometry.topLeft(), entry.preview);

	const auto size = Ui::Emoji::GetSizeLarge();
	const auto esize = size / style::DevicePixelRatio();
	if (const auto emoji = Ui::Emoji::Find(entry.emoji.isEmpty()
			? kNoThemeEmoji
			: entry.emoji)) {
		Ui::Emoji::Draw(
			p,
			emoji,
			size,
			geometry.x() + (geometry.width() - esize) / 2,
			geometry.y()
				+ geometry.height()
				- esize
				- st::chatThemeEmojiBottom);
	}

	if (entry.emoji == _chosen.current()) {
		auto hq = PainterHighQualityEnabler(p);
		const auto width = st::chatThemeChosenWidth;
		auto pen = st::activeLineFg->p;
		pen.setWidth(width);
		p.setPen(pen);
		p.setBrush(Qt::NoBrush);
		const auto add = st::lineWidth + width;
		p.drawRoundedRect(
			geometry.marginsAdded({ add, add, add, add }),
			st::roundRadiusLarge + add,
			st::roundRadiusLarge + add);
	}
}

int ChooseTheme::resizeGetHeight(int newWidth) {
	const auto &title = st::chatThemeTitlePadding;
	const auto top = title.top()
		+ st::boxTitle.style.font->height
		+ title.bottom();
	_list->move(0, top);
	_close->moveToRight(0, 0, newWidth);
	return top
		+ _cards->height()
		+ _wallpaper->height()
		+ st::chatThemeButtonMargin.bottom();
}

void ChooseTheme::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	p.fillRect(e->rect(), st::windowBg);
	p.fillRect(0, 0, width(), st::lineWidth, st::shadowFg);
	const auto &title = st::chatThemeTitlePadding;
	p.setFont(st::boxTitle.style.font);
	p.setPen(st::boxTitleFg);
	p.drawTextLeft(title.left(), title.top(), width(), u"Select theme"_q);
}

void ChooseTheme::keyPressEvent(QKeyEvent *e) {
	if (e->key() == Qt::Key_Escape) {
		_closeRequests.fire({});
	} else {
		RpWidget::keyPressEvent(e);
	}
}

rpl::producer<QString> ChooseTheme::chosen() const {
	return _chosen.changes();
}

rpl::producer<QString> ChooseTheme::applyRequests() const {
	return _applyRequests.events();
}

rpl::producer<> ChooseTheme::wallpaperRequests() const {
	return _wallpaper->clicks() | rpl::to_empty;
}

rpl::producer<> ChooseTheme::closeRequests() const {
	return _closeRequests.events();
}

} // namespace History
