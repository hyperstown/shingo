// This file is part of Shingo, a native Signal client.
#include "ui/logo.h"

#include "ui/style/style_core_scale.h"

#include <QtSvg/QSvgRenderer>

namespace Ui {
namespace {

[[nodiscard]] QImage Render(QSvgRenderer &renderer, int pixels) {
	auto result = QImage(
		QSize(pixels, pixels),
		QImage::Format_ARGB32_Premultiplied);
	result.fill(Qt::transparent);
	auto p = QPainter(&result);
	renderer.render(&p, QRectF(0, 0, pixels, pixels));
	return result;
}

[[nodiscard]] QSvgRenderer &Renderer() {
	static auto result = QSvgRenderer(u":/gui/art/shingo.svg"_q);
	return result;
}

} // namespace

QImage Logo(int size) {
	const auto ratio = style::DevicePixelRatio();
	auto result = Render(Renderer(), size * ratio);
	result.setDevicePixelRatio(ratio);
	return result;
}

QIcon LogoIcon() {
	auto result = QIcon();
	for (const auto size : { 16, 22, 24, 32, 48, 64, 128, 256, 512 }) {
		result.addPixmap(QPixmap::fromImage(Render(Renderer(), size)));
	}
	return result;
}

} // namespace Ui
