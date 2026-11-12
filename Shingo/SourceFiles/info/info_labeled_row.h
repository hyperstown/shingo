// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/widgets/buttons.h"

namespace Ui {
class FlatLabel;
} // namespace Ui

namespace Info {

// A value with what it is under it, like "+1 555 0100" over "Mobile",
// highlighted as a pill in a card.
class LabeledRow final : public Ui::RippleButton {
public:
	LabeledRow(QWidget *parent, const QString &text, const QString &label);

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	QImage prepareRippleMask() const override;

private:
	not_null<Ui::FlatLabel*> _text;
	not_null<Ui::FlatLabel*> _label;

};

} // namespace Info
