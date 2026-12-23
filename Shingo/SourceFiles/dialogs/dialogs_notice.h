// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/widgets/buttons.h"

namespace Ui {
class FlatLabel;
} // namespace Ui

namespace Dialogs {

// Over the chats: messages stopped coming until the user does something
// about it, like Signal-Desktop's LeftPaneDialog.
class Notice final : public Ui::RippleButton {
public:
	Notice(
		QWidget *parent,
		const style::icon &icon,
		const QString &title,
		const QString &text);

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void onStateChanged(State was, StateChangeSource source) override;

	QImage prepareRippleMask() const override;
	QPoint prepareRippleStartPosition() const override;

private:
	[[nodiscard]] QRect card() const;

	const style::icon &_icon;
	const not_null<Ui::FlatLabel*> _title;
	const not_null<Ui::FlatLabel*> _text;

};

} // namespace Dialogs
