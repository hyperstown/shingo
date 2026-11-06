// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/widgets/buttons.h"

namespace Ui {

// A settings button highlighted as a round pill inside it, inset from
// its sides, rather than across its whole width: by default as menus and
// settings have it, or by `margins` with `radius` corners.
class PillButton final : public SettingsButton {
public:
	PillButton(
		QWidget *parent,
		rpl::producer<QString> &&text,
		const style::SettingsButton &st);
	PillButton(
		QWidget *parent,
		rpl::producer<QString> &&text,
		const style::SettingsButton &st,
		const style::margins &margins,
		int radius);

protected:
	void paintEvent(QPaintEvent *e) override;
	QImage prepareRippleMask() const override;

private:
	const style::margins _margins;
	const int _radius = 0;

};

// The same pill for rows of other kinds.
void PaintPill(
	QPainter &p,
	QRect rect,
	const style::margins &margins,
	int radius,
	const style::color &color);
[[nodiscard]] QImage PillRippleMask(
	QSize size,
	const style::margins &margins,
	int radius);

} // namespace Ui
