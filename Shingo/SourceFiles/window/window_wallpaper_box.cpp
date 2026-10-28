// This file is part of Shingo, a native Signal client.
#include "window/window_wallpaper_box.h"

#include "window/window_chat_theme.h"
#include "window/window_wallpaper.h"
#include "ui/button_icon.h"
#include "ui/layers/generic_box.h"
#include "ui/toast/toast.h"
#include "ui/widgets/box_content_divider.h"
#include "ui/widgets/buttons.h"
#include "ui/painter.h"
#include <QtWidgets/QFileDialog>
#include "styles/palette.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

namespace Window {
namespace {

using Theme::Wallpaper;

constexpr auto kTilesInRow = 3;

// The wallpapers as tiles, three in a row, the chat's one checked. The
// default one looks like `base`, the theme's background.
class Grid final : public Ui::RpWidget {
public:
	Grid(
		QWidget *parent,
		std::vector<Wallpaper> wallpapers,
		Wallpaper current,
		Wallpaper base,
		Fn<void(Wallpaper)> chosen);

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	[[nodiscard]] QRect tileRect(int index) const;
	[[nodiscard]] int tileAt(QPoint position) const;
	void paintCheck(QPainter &p, QRect tile);

	const std::vector<Wallpaper> _wallpapers;
	const Wallpaper _current;
	const Wallpaper _base;
	const Fn<void(Wallpaper)> _chosen;
	std::vector<QImage> _thumbnails;
	int _over = -1;
	int _pressed = -1;

};

Grid::Grid(
	QWidget *parent,
	std::vector<Wallpaper> wallpapers,
	Wallpaper current,
	Wallpaper base,
	Fn<void(Wallpaper)> chosen)
: RpWidget(parent)
, _wallpapers(std::move(wallpapers))
, _current(std::move(current))
, _base(std::move(base))
, _chosen(std::move(chosen))
, _thumbnails(_wallpapers.size()) {
	setMouseTracking(true);
	style::PaletteChanged(
	) | rpl::on_next([=] {
		ranges::fill(_thumbnails, QImage());
		update();
	}, lifetime());
}

int Grid::resizeGetHeight(int newWidth) {
	const auto rows = (int(_wallpapers.size()) + kTilesInRow - 1)
		/ kTilesInRow;
	const auto &size = st::wallpaperTileSize;
	return st::wallpaperTilePadding
		+ rows * (size.height() + st::wallpaperTilePadding);
}

QRect Grid::tileRect(int index) const {
	const auto &size = st::wallpaperTileSize;
	const auto skip = st::wallpaperTilePadding;
	const auto row = index / kTilesInRow;
	const auto column = index % kTilesInRow;
	return QRect(
		skip + column * (size.width() + skip),
		skip + row * (size.height() + skip),
		size.width(),
		size.height());
}

int Grid::tileAt(QPoint position) const {
	for (auto i = 0, count = int(_wallpapers.size()); i != count; ++i) {
		if (tileRect(i).contains(position)) {
			return i;
		}
	}
	return -1;
}

void Grid::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	const auto clip = e->rect();
	for (auto i = 0, count = int(_wallpapers.size()); i != count; ++i) {
		const auto tile = tileRect(i);
		if (!tile.intersects(clip)) {
			continue;
		}
		auto &thumbnail = _thumbnails[i];
		if (thumbnail.isNull()) {
			const auto &wallpaper = _wallpapers[i];
			thumbnail = Theme::PrepareWallpaperPreview(
				(wallpaper.type == Wallpaper::Type::Default
					? _base
					: wallpaper),
				tile.size());
		}
		p.drawImage(tile.topLeft(), thumbnail);
		if (_wallpapers[i] == _current) {
			paintCheck(p, tile);
		}
	}
}

void Grid::paintCheck(QPainter &p, QRect tile) {
	const auto size = st::wallpaperCheckSize;
	const auto skip = st::wallpaperCheckSkip;
	const auto check = QRect(
		tile.x() + tile.width() - skip - size,
		tile.y() + tile.height() - skip - size,
		size,
		size);
	{
		auto hq = PainterHighQualityEnabler(p);
		const auto border = st::wallpaperCheckBorder;
		p.setPen(QPen(st::overviewCheckBorder, border));
		p.setBrush(st::overviewCheckBgActive);
		p.drawEllipse(QRectF(check).marginsRemoved(
			QMarginsF(border / 2., border / 2., border / 2., border / 2.)));
	}
	st::wallpaperCheckIcon.paint(p, check.topLeft(), width());
}

void Grid::mouseMoveEvent(QMouseEvent *e) {
	const auto over = tileAt(e->pos());
	if (_over != over) {
		_over = over;
		setCursor((over >= 0) ? style::cur_pointer : style::cur_default);
	}
}

void Grid::mousePressEvent(QMouseEvent *e) {
	if (e->button() == Qt::LeftButton) {
		_pressed = tileAt(e->pos());
	}
}

void Grid::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, -1);
	if (pressed >= 0 && pressed == tileAt(e->pos())) {
		_chosen(_wallpapers[pressed]);
	}
}

void Grid::leaveEventHook(QEvent *e) {
	_over = -1;
	setCursor(style::cur_default);
}

} // namespace

void WallpaperBox(
		not_null<Ui::GenericBox*> box,
		const QString &conversationId) {
	box->setTitle(rpl::single(u"Choose a Wallpaper"_q));
	box->setWidth(st::boxWideWidth);
	box->setMaxHeight(st::boxMaxListHeight);

	const auto current = Theme::ChatWallpaper(conversationId);
	auto wallpapers = Theme::WallpaperPresets();
	if (current.type == Wallpaper::Type::Image) {
		wallpapers.insert(begin(wallpapers) + 1, current);
	}
	const auto chosen = [=](const Wallpaper &wallpaper) {
		Theme::SetChatWallpaper(conversationId, wallpaper);
		box->closeBox();
	};

	box->addSkip(st::wallpaperFileSkip);
	const auto file = box->addRow(
		object_ptr<Ui::SettingsButton>(
			box,
			rpl::single(u"Choose from file"_q),
			st::wallpaperFileButton),
		style::margins());
	Ui::AddButtonIcon(file, st::wallpaperFileIcon);
	file->setClickedCallback([=] {
		const auto path = QFileDialog::getOpenFileName(
			box->window(),
			u"Choose an Image"_q,
			QString(),
			u"Images (*.jpg *.jpeg *.png *.webp *.bmp *.gif)"_q);
		if (path.isEmpty()) {
			return;
		} else if (const auto wallpaper = Theme::ImportWallpaper(path)) {
			chosen(*wallpaper);
		} else {
			Ui::Toast::Show(box->window(), u"Couldn't open the image."_q);
		}
	});
	box->addSkip(st::wallpaperFileSkip);
	box->addRow(object_ptr<Ui::BoxContentDivider>(box), style::margins());
	const auto theme = Theme::FindChatTheme(
		Theme::ChatThemeEmoji(conversationId));
	box->addRow(
		object_ptr<Grid>(
			box,
			std::move(wallpapers),
			current,
			theme ? theme->background() : Wallpaper(),
			chosen),
		style::margins());

	box->addButton(rpl::single(u"Close"_q), [=] {
		box->closeBox();
	});
}

} // namespace Window
