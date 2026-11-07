// This file is part of Shingo, a native Signal client.
#include "ui/typing_dots.h"

#include "ui/effects/animation_value.h"
#include "ui/painter.h"
#include "styles/style_widgets.h"

namespace Ui {
namespace {

constexpr auto kDotsCount = 3;

} // namespace

int TypingDotsWidth() {
	return st::historySendActionTypingPosition.x()
		+ kDotsCount * st::historySendActionTypingDelta;
}

void PaintTypingDots(
		QPainter &p,
		const style::color &color,
		int x,
		int baseline,
		crl::time now) {
	const auto period = st::historySendActionTypingDuration;
	const auto half = st::historySendActionTypingHalfPeriod;
	const auto small = st::historySendActionTypingSmallNumerator
		/ st::historySendActionTypingDenominator;
	const auto large = st::historySendActionTypingLargeNumerator
		/ st::historySendActionTypingDenominator;
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(Qt::NoPen);
	p.setBrush(color);
	auto frame = anim::Disabled() ? 0 : int(now % period);
	auto position = QPointF(x + 0.5, baseline - 0.5)
		+ st::historySendActionTypingPosition;
	for (auto i = 0; i != kDotsCount; ++i) {
		auto radius = small;
		if (frame < half) {
			radius += (large - small) * anim::easeOutCirc(1., float64(frame) / half);
		} else if (frame < 2 * half) {
			radius += (large - small)
				* (1. - anim::easeOutCirc(1., float64(frame - half) / half));
		}
		p.drawEllipse(position, radius, radius);
		position.setX(position.x() + st::historySendActionTypingDelta);
		frame = (frame + period - st::historySendActionTypingDeltaTime)
			% period;
	}
}

} // namespace Ui
