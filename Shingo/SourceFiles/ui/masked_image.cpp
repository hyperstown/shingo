// This file is part of Shingo, a native Signal client.
#include "ui/masked_image.h"

#include "ui/painter.h"

#include <QtGui/QPainterPath>

namespace Ui {

QImage MaskedImage(QImage image, const QPainterPath &shape) {
	image = std::move(image).convertToFormat(
		QImage::Format_ARGB32_Premultiplied);
	auto mask = QImage(image.size(), QImage::Format_ARGB32_Premultiplied);
	mask.setDevicePixelRatio(image.devicePixelRatio());
	mask.fill(Qt::transparent);
	{
		auto p = QPainter(&mask);
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(Qt::white);
		p.drawPath(shape);
	}
	auto p = QPainter(&image);
	p.setCompositionMode(QPainter::CompositionMode_DestinationIn);
	p.drawImage(0, 0, mask);
	p.end();
	return image;
}

} // namespace Ui
