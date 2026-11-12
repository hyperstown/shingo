// This file is part of Shingo, a native Signal client.
#include "info/info_labeled_row.h"

#include "ui/pill_button.h"
#include "ui/qt_object_factory.h"
#include "ui/widgets/labels.h"
#include "styles/palette.h"
#include "styles/style_info.h"
#include "styles/style_widgets.h"

namespace Info {

LabeledRow::LabeledRow(
	QWidget *parent,
	const QString &text,
	const QString &label)
: RippleButton(parent, st::defaultRippleAnimation)
, _text(Ui::CreateChild<Ui::FlatLabel>(this, text, st::infoLabeledText))
, _label(Ui::CreateChild<Ui::FlatLabel>(this, label, st::infoLabeledLabel)) {
	_text->setAttribute(Qt::WA_TransparentForMouseEvents);
	_label->setAttribute(Qt::WA_TransparentForMouseEvents);
}

int LabeledRow::resizeGetHeight(int newWidth) {
	const auto &padding = st::infoLabeledPadding;
	const auto available = std::max(
		newWidth - padding.left() - padding.right(),
		1);
	_text->resizeToWidth(std::min(_text->textMaxWidth(), available));
	_text->moveToLeft(padding.left(), padding.top(), newWidth);
	const auto labelTop = padding.top()
		+ _text->height()
		+ st::infoLabeledLabelSkip;
	_label->resizeToWidth(std::min(_label->textMaxWidth(), available));
	_label->moveToLeft(padding.left(), labelTop, newWidth);
	return labelTop + _label->height() + padding.bottom();
}

void LabeledRow::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	if (isOver() || isDown()) {
		Ui::PaintPill(
			p,
			rect(),
			st::infoCardRowMargin,
			st::infoCardRowRadius,
			st::windowBgOver);
	}
	paintRipple(p, 0, 0);
}

QImage LabeledRow::prepareRippleMask() const {
	return Ui::PillRippleMask(
		size(),
		st::infoCardRowMargin,
		st::infoCardRowRadius);
}

} // namespace Info
