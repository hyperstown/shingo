// This file is part of Shingo, a native Signal client.
#include "chat_helpers/emoji_panel.h"

#include "chat_helpers/emoji_list.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/ui_utility.h"
#include "window/window_theme.h"
#include <QtGui/QCursor>
#include <QtWidgets/QApplication>
#include "styles/palette.h"
#include "styles/style_chat_helpers.h"
#include "styles/style_widgets.h"

namespace ChatHelpers {
namespace {

// How long Telegram's panel waits after the mouse left before hiding.
constexpr auto kHideTimeout = crl::time(300);

} // namespace

EmojiPanel::EmojiPanel(QWidget *parent, Mode mode)
: RpWidget(parent)
, _mode(mode)
, _selector(Ui::CreateChild<EmojiSelector>(this))
, _shadow(st::emojiPanAnimation.shadow)
, _hideTimer([=] { hideByTimer(); }) {
	setContentHeight(st::emojiPanMaxHeight);
	if (_mode == Mode::Popup) {
		_origin = Ui::PanelAnimation::Origin::TopLeft;
		_selector->chosen(
		) | rpl::on_next([=] {
			hideAnimated();
		}, lifetime());
	}
	qApp->installEventFilter(this);
	hideChildren();
	hide();
}

rpl::producer<EmojiPtr> EmojiPanel::chosen() const {
	return _selector->chosen();
}

QRect EmojiPanel::innerRect() const {
	return rect().marginsRemoved(st::emojiPanMargins);
}

void EmojiPanel::setContentHeight(int height) {
	const auto inner = QRect(0, 0, st::emojiPanWidth, height);
	resize(inner.marginsAdded(st::emojiPanMargins).size());
	// Inside the card's outline, like the composer's contents.
	const auto line = st::lineWidth;
	_selector->setGeometry(
		innerRect().marginsRemoved({ line, line, line, line }));
}

void EmojiPanel::moveBottomRight(int bottom, int right) {
	const auto &margins = st::emojiPanMargins;
	const auto added = margins.top() + margins.bottom();
	const auto wanted = int(base::SafeRound(
		st::emojiPanHeightRatio * bottom)) - added;
	setContentHeight(std::clamp(
		wanted,
		st::emojiPanMinHeight,
		st::emojiPanMaxHeight));
	move(std::max(right - width(), 0), bottom - height());
}

void EmojiPanel::moveNear(QPoint point) {
	const auto &margins = st::emojiPanMargins;
	const auto parent = parentWidget()->rect();
	const auto added = margins.top() + margins.bottom();
	setContentHeight(std::clamp(
		parent.height() - added,
		1,
		st::emojiPanPopupHeight));
	const auto left = std::clamp(
		point.x() - margins.left(),
		0,
		std::max(parent.width() - width(), 0));
	const auto below = point.y() - margins.top();
	const auto fits = (below + height() <= parent.height());
	_origin = fits
		? Ui::PanelAnimation::Origin::TopLeft
		: Ui::PanelAnimation::Origin::BottomLeft;
	move(left, fits ? below : std::max(parent.height() - height(), 0));
}

void EmojiPanel::attachTo(not_null<QWidget*> button) {
	_button = button.get();
}

bool EmojiPanel::shown() const {
	return !isHidden() && !_hiding;
}

void EmojiPanel::showAnimated() {
	_hideTimer.cancel();
	if (isHidden()) {
		_savedFocus = QApplication::focusWidget();
		_selector->showStarted();
		raise();
		show();
		startShowAnimation();
	} else if (_hiding) {
		startOpacityAnimation(false);
	}
}

void EmojiPanel::hideAnimated() {
	if (isHidden() || _hiding) {
		return;
	}
	_hideTimer.cancel();
	startOpacityAnimation(true);
}

void EmojiPanel::toggleAnimated() {
	if (isHidden() || _hiding) {
		showAnimated();
	} else {
		hideAnimated();
	}
}

void EmojiPanel::hideFast() {
	if (isHidden()) {
		return;
	}
	_hideTimer.cancel();
	_hiding = false;
	_a_opacity.stop();
	hideFinished();
}

void EmojiPanel::hideFinished() {
	// Otherwise the focus would go on to whatever is next.
	const auto focused = QApplication::focusWidget();
	if (focused && isAncestorOf(focused)) {
		if (const auto saved = base::take(_savedFocus)) {
			saved->setFocus();
		} else {
			focused->clearFocus();
		}
	}
	hide();
	_a_show.stop();
	_showAnimation.reset();
	_cache = QPixmap();
	_hiding = false;
	_selector->hideFinished();
}

void EmojiPanel::hideByTimer() {
	if (isHidden() || _selector->preventAutoHide()) {
		return;
	}
	const auto cursor = QCursor::pos();
	const auto overButton = _button
		&& _button->rect().contains(_button->mapFromGlobal(cursor));
	if (!overButton && !rect().contains(mapFromGlobal(cursor))) {
		hideAnimated();
	}
}

void EmojiPanel::startShowAnimation() {
	if (!_a_show.animating()) {
		auto cache = base::take(_cache);
		auto opacity = base::take(_a_opacity);
		showChildren();
		Ui::SendPendingMoveResizeEvents(this);
		const auto ratio = style::DevicePixelRatio();
		auto image = QImage(
			size() * ratio,
			QImage::Format_ARGB32_Premultiplied);
		image.setDevicePixelRatio(ratio);
		image.fill(Qt::transparent);
		{
			auto p = QPainter(&image);
			Ui::RenderWidget(p, _selector, _selector->pos());
			Window::Theme::PaintCardOutline(
				p,
				innerRect(),
				st::emojiPanRadius);
		}
		_a_opacity = base::take(opacity);
		_cache = base::take(cache);

		_showAnimation = std::make_unique<Ui::PanelAnimation>(
			st::emojiPanAnimation,
			_origin);
		const auto inner = innerRect();
		_showAnimation->setFinalImage(
			std::move(image),
			QRect(inner.topLeft() * ratio, inner.size() * ratio),
			st::emojiPanRadius);
		_showAnimation->start();
	}
	hideChildren();
	_a_show.start([=] { update(); }, 0., 1., st::emojiPanShowDuration);
}

void EmojiPanel::startOpacityAnimation(bool hiding) {
	if (!_a_opacity.animating()) {
		auto show = base::take(_a_show);
		auto showAnimation = base::take(_showAnimation);
		_hiding = false;
		showChildren();
		_cache = Ui::GrabWidget(this);
		_a_show = base::take(show);
		_showAnimation = base::take(showAnimation);
	}
	_hiding = hiding;
	hideChildren();
	_a_opacity.start(
		[=] {
			update();
			if (_a_opacity.animating()) {
				return;
			} else if (_hiding) {
				hideFinished();
			} else if (!_a_show.animating()) {
				showChildren();
			}
		},
		_hiding ? 1. : 0.,
		_hiding ? 0. : 1.,
		st::emojiPanDuration);
}

void EmojiPanel::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);

	// Painting can finish the show animation.
	const auto opacityAnimating = _a_opacity.animating();
	const auto showAnimating = _a_show.animating();
	if (_showAnimation && !showAnimating) {
		_showAnimation.reset();
		if (!opacityAnimating) {
			showChildren();
		}
	}
	if (showAnimating) {
		if (const auto opacity = _a_opacity.value(_hiding ? 0. : 1.)) {
			_showAnimation->paintFrame(
				p,
				0,
				0,
				width(),
				_a_show.value(1.),
				opacity);
		}
	} else if (opacityAnimating) {
		p.setOpacity(_a_opacity.value(_hiding ? 0. : 1.));
		p.drawPixmap(0, 0, _cache);
	} else if (_hiding || isHidden()) {
		hideFinished();
	} else {
		_cache = QPixmap();
		_shadow.paint(p, innerRect(), st::emojiPanRadius);
		Window::Theme::PaintCardOutline(
			p,
			innerRect(),
			st::emojiPanRadius);
	}
}

void EmojiPanel::enterEventHook(QEnterEvent *e) {
	_hideTimer.cancel();
	if (_mode == Mode::Hover && _hiding) {
		showAnimated();
	}
}

void EmojiPanel::leaveEventHook(QEvent *e) {
	if (_mode == Mode::Hover) {
		_hideTimer.callOnce(kHideTimeout);
	}
}

bool EmojiPanel::eventFilter(QObject *o, QEvent *e) {
	const auto type = e->type();
	if (_mode == Mode::Hover && o == _button) {
		if (type == QEvent::Enter) {
			showAnimated();
		} else if (type == QEvent::Leave) {
			_hideTimer.callOnce(kHideTimeout);
		}
	}
	if (!shown()) {
		return false;
	} else if (type == QEvent::KeyPress
		&& static_cast<QKeyEvent*>(e)->key() == Qt::Key_Escape) {
		hideAnimated();
		return true;
	} else if (type == QEvent::MouseButtonPress) {
		const auto widget = qobject_cast<QWidget*>(o);
		if (!widget || widget->window() != window()) {
			return false;
		}
		const auto global = static_cast<QMouseEvent*>(e)
			->globalPosition().toPoint();
		const auto inside = innerRect().contains(mapFromGlobal(global));
		const auto onButton = _button
			&& _button->rect().contains(_button->mapFromGlobal(global));
		if (!inside && !onButton) {
			hideAnimated();
		}
	}
	return false;
}

void EmojiButton::paintEvent(QPaintEvent *e) {
	IconButton::paintEvent(e);

	auto p = QPainter(this);
	const auto &st = this->st();
	const auto &icon = isOver() ? st.iconOver : st.icon;
	auto position = st.iconPosition;
	if (position.x() < 0) {
		position.setX((width() - icon.width()) / 2);
	}
	if (position.y() < 0) {
		position.setY((height() - icon.height()) / 2);
	}
	const auto skipx = icon.width() / 4;
	const auto skipy = icon.height() / 4;
	const auto inner = QRectF(
		position.x() + skipx,
		position.y() + skipy,
		icon.width() - 2 * skipx,
		icon.height() - 2 * skipy);
	auto pen = (isOver()
		? st::historyEmojiCircleFgOver
		: st::historyEmojiCircleFg)->p;
	pen.setWidthF(style::ConvertScaleExact(st::historyEmojiCircleLine));
	pen.setCapStyle(Qt::RoundCap);
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(pen);
	p.setBrush(Qt::NoBrush);
	p.drawEllipse(inner);
}

} // namespace ChatHelpers
