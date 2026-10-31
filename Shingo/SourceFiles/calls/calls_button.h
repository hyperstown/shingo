// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "ui/effects/animations.h"
#include "ui/widgets/buttons.h"

namespace style {
struct CallButton;
} // namespace style

namespace Ui {
class FlatLabel;
} // namespace Ui

namespace Calls {

// A round call control with its label under it, which can turn into
// another one, as mute does. Ported from Telegram Desktop's
// ui/controls/call_button.cpp.
class Button final : public Ui::RippleButton {
public:
	Button(
		QWidget *parent,
		const style::CallButton &stFrom,
		const style::CallButton *stTo = nullptr);

	// From the first style (0) to the second (1).
	void setProgress(float64 progress);
	void setText(rpl::producer<QString> text);
	// A small button over the corner, cut out of this one, which follows
	// its progress.
	not_null<Button*> addCornerButton(
		const style::CallButton &stFrom,
		const style::CallButton *stTo = nullptr);

private:
	void paintEvent(QPaintEvent *e) override;
	void enterEventHook(QEnterEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void onStateChanged(State was, StateChangeSource source) override;

	QImage prepareRippleMask() const override;
	QPoint prepareRippleStartPosition() const override;

	void init();
	[[nodiscard]] bool inBackground(QPoint point) const;
	void refreshOverState(QPoint point);
	[[nodiscard]] QPoint iconPosition(
		not_null<const style::CallButton*> st) const;
	void mixIconMasks();

	not_null<const style::CallButton*> _stFrom;
	const style::CallButton *_stTo = nullptr;
	Button *_corner = nullptr;
	float64 _progress = 0.;
	rpl::variable<QString> _text;
	object_ptr<Ui::FlatLabel> _label = { nullptr };

	QImage _bgMask, _bg;
	QPixmap _bgFrom, _bgTo;
	QImage _iconMixedMask, _iconFrom, _iconTo, _iconMixed;

};

} // namespace Calls
