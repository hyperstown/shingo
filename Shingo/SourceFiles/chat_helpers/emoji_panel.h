// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/timer.h"
#include "ui/effects/animations.h"
#include "ui/effects/panel_animation.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/shadow.h"
#include "ui/emoji_config.h"
#include "ui/rp_widget.h"

namespace ChatHelpers {

class EmojiSelector;

// Telegram's emoji panel: the selector in a rounded box with a shadow,
// growing out of a corner when shown and fading when hidden.
class EmojiPanel final : public Ui::RpWidget {
public:
	enum class Mode {
		// Shown while the mouse is over its button or over it.
		Hover,
		// Shown until a click outside or Escape.
		Popup,
	};
	EmojiPanel(QWidget *parent, Mode mode);

	[[nodiscard]] rpl::producer<EmojiPtr> chosen() const;

	// Where the box goes, in the parent's coordinates: its bottom right
	// corner, with the height fitting the space above it.
	void moveBottomRight(int bottom, int right);
	// Its top left corner near `point`, inside the parent.
	void moveNear(QPoint point);

	// Shows and hides it with the mouse over `button`.
	void attachTo(not_null<QWidget*> button);

	void showAnimated();
	void hideAnimated();
	void toggleAnimated();
	void hideFast();
	[[nodiscard]] bool shown() const;

protected:
	void paintEvent(QPaintEvent *e) override;
	void enterEventHook(QEnterEvent *e) override;
	void leaveEventHook(QEvent *e) override;
	bool eventFilter(QObject *o, QEvent *e) override;

private:
	[[nodiscard]] QRect innerRect() const;
	void setContentHeight(int height);
	void startShowAnimation();
	void startOpacityAnimation(bool hiding);
	void hideFinished();
	void hideByTimer();

	const Mode _mode;
	const not_null<EmojiSelector*> _selector;
	const Ui::BoxShadow _shadow;
	Ui::PanelAnimation::Origin _origin
		= Ui::PanelAnimation::Origin::BottomRight;
	std::unique_ptr<Ui::PanelAnimation> _showAnimation;
	Ui::Animations::Simple _a_show;
	Ui::Animations::Simple _a_opacity;
	QPixmap _cache;
	bool _hiding = false;
	base::Timer _hideTimer;
	QPointer<QWidget> _button;
	QPointer<QWidget> _savedFocus;

};

// The composer's emoji button: Telegram's face in a circle.
class EmojiButton final : public Ui::IconButton {
public:
	using IconButton::IconButton;

protected:
	void paintEvent(QPaintEvent *e) override;

};

} // namespace ChatHelpers
