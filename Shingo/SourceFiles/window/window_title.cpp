// This file is part of Shingo, a native Signal client.
#include "window/window_title.h"

#include "ui/platform/ui_platform_window_title.h"
#include "ui/widgets/rp_window.h"
#include "styles/style_widgets.h"
#include "styles/style_window.h"

namespace Window {
namespace {

constexpr auto kTitleAreaProperty = "shingoTitleArea";

[[nodiscard]] Ui::WindowTitleHitTestFlags TitleAreaHit(
		not_null<QWidget*> body,
		QPoint point) {
	using Flag = Ui::WindowTitleHitTestFlag;
	const auto child = body->childAt(point);
	const auto widget = child ? child : body.get();
	const auto area = widget->property(kTitleAreaProperty);
	if (!area.isValid()) {
		return Flag::None;
	} else if (area.toInt() == int(TitleArea::Drag)) {
		return Flag::Move;
	}
	return Flag::Move | Flag::Maximize | Flag::Menu;
}

} // namespace

CardTitle::CardTitle(not_null<Ui::RpWindow*> window)
: _window(window)
, _controls(std::make_unique<Ui::Platform::SeparateTitleControls>(
	window->body(),
	st::windowCardTitle,
	nullptr)) {
	// A title bar of no height keeps the window's own frame: its
	// shadow, round corners and edges to resize it by.
	window->setTitleStyle(st::windowCardTitle);
	const auto raw = _controls.get();
	auto &lifetime = raw->wrap.lifetime();
	window->hitTestRequests(
	) | rpl::on_next([=](not_null<Ui::Platform::HitTestRequest*> request) {
		const auto result = raw->controls.hitTest(request->point);
		if (result != Ui::Platform::HitTestResult::None) {
			request->result = result;
		}
	}, lifetime);
	Ui::Platform::SetupSemiNativeSystemButtons(
		&raw->controls,
		window,
		lifetime);
	const auto body = window->body();
	MarkTitleArea(body, TitleArea::Full);
	window->setBodyTitleArea([=](QPoint point) {
		return TitleAreaHit(body, point);
	});
	rpl::combine(
		body->sizeValue(),
		raw->controls.layout().value()
	) | rpl::on_next([=] {
		updateGeometry();
	}, lifetime);
}

CardTitle::~CardTitle() = default;

rpl::producer<TitleControlsSpace> CardTitle::spaceValue() const {
	return _space.value();
}

void CardTitle::raise() {
	_controls->wrap.raise();
}

void CardTitle::updateGeometry() {
	const auto width = _window->body()->width();
	auto &wrap = _controls->wrap;
	const auto height = st::windowCardTitleButton.height;
	// Laid out at a side of all the width first, to measure them.
	wrap.resize(width, height);
	const auto controls = _controls->controls.geometry().width();
	const auto left = _controls->controls.layout().current().onLeft();
	const auto &position = st::windowCardTitlePosition;
	wrap.setGeometry(
		left ? position.x() : (width - position.x() - controls),
		position.y(),
		controls,
		height);
	const auto space = controls ? (controls + st::windowCardTitleSkip) : 0;
	_space = left
		? TitleControlsSpace{ .left = space }
		: TitleControlsSpace{ .right = space };
	wrap.raise();
}

void MarkTitleArea(not_null<QWidget*> widget, TitleArea area) {
	widget->setProperty(kTitleAreaProperty, int(area));
}

} // namespace Window
