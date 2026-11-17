// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/rp_widget.h"

namespace Ui {
class RpWindow;
} // namespace Ui

namespace Ui::Platform {
struct SeparateTitleControls;
} // namespace Ui::Platform

namespace Window {

// What the cards at the window's sides keep free in their headers for
// its buttons.
struct TitleControlsSpace {
	int left = 0;
	int right = 0;

	friend inline bool operator==(
		const TitleControlsSpace &,
		const TitleControlsSpace &) = default;
};

// A window without a title bar, like a Mac app's: its buttons sit in the
// header row at their side of the window, on the side the desktop puts
// them, and the window moves by the headers' empty parts and the
// background between the cards.
class CardTitle final {
public:
	explicit CardTitle(not_null<Ui::RpWindow*> window);
	~CardTitle();

	[[nodiscard]] rpl::producer<TitleControlsSpace> spaceValue() const;
	// Over what the window shows, after it changes.
	void raise();

private:
	void updateGeometry();

	const not_null<Ui::RpWindow*> _window;
	const std::unique_ptr<Ui::Platform::SeparateTitleControls> _controls;
	rpl::variable<TitleControlsSpace> _space;

};

enum class TitleArea {
	// A press there and a move drag the window.
	Drag,
	// Also a double click maximizes it and a right click shows its menu.
	Full,
};

// The widget's own background, where none of its children are, is the
// window's title area.
void MarkTitleArea(not_null<QWidget*> widget, TitleArea area);

} // namespace Window
