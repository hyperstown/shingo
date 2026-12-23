// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/widgets/buttons.h"
#include "ui/widgets/shadow.h"

namespace History {

// Goes to the newest messages, or first to those not read yet, whose
// number it shows: Telegram's button, as a round card like the
// composer's under it.
class JumpDownButton final : public Ui::RippleButton {
public:
	explicit JumpDownButton(QWidget *parent);

	// Where the button is, with room for its shadow around it.
	[[nodiscard]] QRect card() const;
	void setUnreadCount(int count);

protected:
	void paintEvent(QPaintEvent *e) override;
	QImage prepareRippleMask() const override;
	QPoint prepareRippleStartPosition() const override;

private:
	const Ui::BoxShadow _shadow;
	int _unreadCount = 0;

};

} // namespace History
