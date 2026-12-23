// This file is part of Shingo, a native Signal client.
#include "core/core_service.h"
#include "core/flavor.h"
#include "core/integrations.h"
#include "core/sandbox.h"
#include "core/settings.h"
#include "core/single_instance.h"
#include "media/media_prepare.h"
#include "window/main_window.h"
#include "window/window_captcha.h"
#include "window/window_launcher.h"
#include "window/window_theme.h"
#include "window/window_tray.h"
#include "base/call_delayed.h"
#include "base/concurrent_timer.h"
#include "base/invoke_queued.h"
#include "ui/effects/animations.h"
#include "ui/widgets/popup_menu.h"
#include "ui/widgets/rp_window.h"
#include "ui/logo.h"
#include "ui/main_queue_processor.h"
#include "ui/emoji_config.h"
#include "ui/style/style_core_scale.h"

#include <QtGui/QClipboard>
#include <QtGui/QGuiApplication>
#include <QtGui/QInputMethodEvent>
#include <QtGui/QMouseEvent>
#include <QtGui/QScreen>
#include <QtCore/qmath.h>

#include <QtCore/QDir>
#include <QtCore/QFileInfo>
#include <QtCore/QMimeData>
#include <QtCore/QUrl>
#include <QtWidgets/QAbstractScrollArea>
#include <QtWidgets/QMessageBox>
#include <qpa/qplatformscreen.h>

namespace {

constexpr auto kScreenshotDelay = crl::time(1500);

// Development aid: SHINGO_SCREENSHOT=file renders the window (and any
// open menus) to images and quits. SHINGO_SCREENSHOT_CLICK lists steps to do first, one per
// delay, separated by ';': "x,y" clicks there, "r:x,y" asks for the context
// menu there, "menu:Text" picks that item of the open menu, "m:x,y" clicks
// there in the open menu, "w:x,y" in a chat or call window that's open
// next to this one, "key:Up" presses a key in the focused widget.
// "d:x,y" presses the mouse there and holds it, "v:x,y" moves it while
// held and "u:x,y" releases it. "s:x,y,delta" turns the mouse wheel
// there, up for a positive delta (120 is one notch). "text:..." types the
// text in the focused widget, "wait" just waits a step. "copy:path" puts
// a file on the clipboard as a file manager does, "copy-image:path" a
// picture as a browser does, for "key:Ctrl+V".
// Menus take clicks only once the mouse moved over them a few times.
void Click(not_null<QWidget*> window, QPoint point, int moves = 1) {
	const auto target = window->childAt(point);
	if (!target) {
		return;
	}
	const auto local = target->mapFrom(window, point);
	// Sent events skip the focus a real click gives.
	for (auto widget = target; widget; widget = widget->parentWidget()) {
		if (widget->focusPolicy() & Qt::ClickFocus) {
			widget->setFocus(Qt::MouseFocusReason);
			break;
		} else if (widget->isWindow()) {
			break;
		}
	}
	auto types = std::vector<QEvent::Type>(moves, QEvent::MouseMove);
	types.push_back(QEvent::MouseButtonPress);
	types.push_back(QEvent::MouseButtonRelease);
	for (const auto type : types) {
		auto event = QMouseEvent(
			type,
			local,
			target->mapToGlobal(local),
			(type == QEvent::MouseMove) ? Qt::NoButton : Qt::LeftButton,
			(type == QEvent::MouseButtonPress) ? Qt::LeftButton : Qt::NoButton,
			Qt::NoModifier);
		QCoreApplication::sendEvent(target, &event);
	}
}

// The widget a held mouse button went down on gets what follows.
QPointer<QWidget> Held;

void SendHeld(
		not_null<QWidget*> window,
		QPoint point,
		QEvent::Type type) {
	if (type == QEvent::MouseButtonPress) {
		Held = window->childAt(point);
	}
	const auto target = Held.data();
	if (!target) {
		return;
	}
	const auto local = target->mapFrom(window, point);
	auto event = QMouseEvent(
		type,
		local,
		target->mapToGlobal(local),
		(type == QEvent::MouseMove) ? Qt::NoButton : Qt::LeftButton,
		(type == QEvent::MouseButtonRelease) ? Qt::NoButton : Qt::LeftButton,
		Qt::NoModifier);
	QCoreApplication::sendEvent(target, &event);
	if (type == QEvent::MouseButtonRelease) {
		Held = nullptr;
	}
}

void ContextMenu(not_null<QWidget*> window, QPoint point) {
	const auto target = window->childAt(point);
	if (!target) {
		return;
	}
	const auto local = target->mapFrom(window, point);
	auto event = QContextMenuEvent(
		QContextMenuEvent::Mouse,
		local,
		target->mapToGlobal(local));
	QCoreApplication::sendEvent(target, &event);
}

void PickMenuItem(const QString &text) {
	for (const auto widget : QApplication::topLevelWidgets()) {
		const auto menu = dynamic_cast<Ui::PopupMenu*>(widget);
		if (!menu || !menu->isVisible()) {
			continue;
		}
		for (const auto action : menu->actions()) {
			if (action->text() == text) {
				// Menu callbacks are queued, so the menu has to stay alive
				// until they ran; then it closes, as after a real click.
				action->trigger();
				crl::on_main(menu, [=] {
					menu->hideMenu(true);
				});
				return;
			}
		}
	}
}

void PressKey(not_null<QWidget*> window, const QString &name) {
	// An open menu takes the keys, like it grabs the keyboard for real.
	// Offscreen, the focus stays in a menu after it closed, as the window
	// isn't active again; then the window's own focus is the one.
	auto target = QApplication::focusWidget();
	if (!target || !target->window()->isVisible()) {
		target = window->focusWidget();
	}
	for (const auto widget : QApplication::topLevelWidgets()) {
		if (dynamic_cast<Ui::PopupMenu*>(widget) && widget->isVisible()) {
			target = widget;
		}
	}
	const auto key = QKeySequence::fromString(name);
	if (!target || key.isEmpty()) {
		return;
	}
	// "key:a" types the letter too.
	const auto text = (name.size() == 1) ? name : QString();
	// The press may close what took it, like Esc a box.
	const auto weak = QPointer<QWidget>(target);
	for (const auto type : { QEvent::KeyPress, QEvent::KeyRelease }) {
		if (!weak) {
			break;
		}
		auto event = QKeyEvent(
			type,
			key[0].key(),
			key[0].keyboardModifiers(),
			text);
		QCoreApplication::sendEvent(weak.data(), &event);
	}
}

[[nodiscard]] QWidget *OpenMenu() {
	for (const auto widget : QApplication::topLevelWidgets()) {
		if (dynamic_cast<Ui::PopupMenu*>(widget) && widget->isVisible()) {
			return widget;
		}
	}
	return nullptr;
}

// A chat or call window of its own, other than the main one.
[[nodiscard]] QWidget *OtherWindow(not_null<QWidget*> window) {
	for (const auto widget : QApplication::topLevelWidgets()) {
		if (widget != window.get()
			&& widget->isVisible()
			&& dynamic_cast<Ui::RpWindow*>(widget)) {
			return widget;
		}
	}
	return nullptr;
}

void Step(not_null<QWidget*> window, const QString &step) {
	if (step.startsWith(u"menu:"_q)) {
		PickMenuItem(step.mid(5));
	} else if (step.startsWith(u"m:"_q)) {
		const auto coordinates = step.mid(2).split(',');
		if (const auto menu = OpenMenu(); menu && coordinates.size() == 2) {
			const auto x = coordinates[0].toInt();
			const auto y = coordinates[1].toInt();
			Click(menu, QPoint(x, y), 8);
		}
	} else if (step.startsWith(u"w:"_q)) {
		const auto coordinates = step.mid(2).split(',');
		const auto other = OtherWindow(window);
		if (other && coordinates.size() == 2) {
			const auto x = coordinates[0].toInt();
			const auto y = coordinates[1].toInt();
			Click(other, QPoint(x, y));
		}
	} else if (step.startsWith(u"key:"_q)) {
		PressKey(window, step.mid(4));
	} else if (step.startsWith(u"text:"_q)) {
		auto target = QApplication::focusWidget();
		if (!target || !target->window()->isVisible()) {
			target = window->focusWidget();
		}
		if (target) {
			auto event = QInputMethodEvent();
			event.setCommitString(step.mid(5));
			QCoreApplication::sendEvent(target, &event);
		}
	} else if (step.startsWith(u"copy:"_q)) {
		// As a file manager copies a file.
		const auto data = new QMimeData();
		data->setUrls({ QUrl::fromLocalFile(step.mid(5)) });
		QGuiApplication::clipboard()->setMimeData(data);
	} else if (step.startsWith(u"copy-image:"_q)) {
		// As a browser copies a picture.
		QGuiApplication::clipboard()->setImage(QImage(step.mid(11)));
	} else if (step == u"wait"_q) {
	} else if (step.startsWith(u"s:"_q)) {
		const auto values = step.mid(2).split(',');
		if (values.size() != 3) {
			return;
		}
		const auto point = QPoint(values[0].toInt(), values[1].toInt());
		// Sent wheel events don't go up to the parents: the scroll
		// area under the mouse gets it.
		auto target = window->childAt(point);
		while (target && !qobject_cast<QAbstractScrollArea*>(target)) {
			target = target->parentWidget();
		}
		if (!target) {
			return;
		}
		target = static_cast<QAbstractScrollArea*>(target)->viewport();
		const auto delta = QPoint(0, values[2].toInt());
		auto event = QWheelEvent(
			target->mapFrom(window, point),
			window->mapToGlobal(point),
			QPoint(),
			delta,
			Qt::NoButton,
			Qt::NoModifier,
			Qt::NoScrollPhase,
			false);
		QCoreApplication::sendEvent(target, &event);
	} else if (step.startsWith(u"d:"_q)
		|| step.startsWith(u"v:"_q)
		|| step.startsWith(u"u:"_q)) {
		const auto coordinates = step.mid(2).split(',');
		if (coordinates.size() != 2) {
			return;
		}
		const auto type = step.startsWith(u"d:"_q)
			? QEvent::MouseButtonPress
			: step.startsWith(u"v:"_q)
			? QEvent::MouseMove
			: QEvent::MouseButtonRelease;
		SendHeld(
			window,
			QPoint(coordinates[0].toInt(), coordinates[1].toInt()),
			type);
	} else {
		const auto context = step.startsWith(u"r:"_q);
		const auto coordinates = step.mid(context ? 2 : 0).split(',');
		if (coordinates.size() != 2) {
			return;
		}
		const auto point = QPoint(
			coordinates[0].toInt(),
			coordinates[1].toInt());
		if (context) {
			ContextMenu(window, point);
		} else {
			Click(window, point);
		}
	}
}

void ScheduleScreenshot(not_null<QWidget*> window) {
	const auto path = qEnvironmentVariable("SHINGO_SCREENSHOT");
	if (path.isEmpty()) {
		return;
	}
	// SHINGO_SCREENSHOT_SIZE=1400x800 sizes the window first.
	const auto size = qEnvironmentVariable("SHINGO_SCREENSHOT_SIZE").split('x');
	if (size.size() == 2 && size[0].toInt() > 0 && size[1].toInt() > 0) {
		window->resize(size[0].toInt(), size[1].toInt());
	}
	window->activateWindow();
	auto delay = kScreenshotDelay;
	const auto steps = qEnvironmentVariable("SHINGO_SCREENSHOT_CLICK")
		.split(';', Qt::SkipEmptyParts);
	for (const auto &step : steps) {
		base::call_delayed(delay, window, [=] { Step(window, step); });
		delay += kScreenshotDelay;
	}
	base::call_delayed(delay + kScreenshotDelay, window, [=] {
		window->grab().save(path);
		// Popup menus and chat windows are windows of their own:
		// "out.png" gets "out-menu1.png", "out-window1.png" and so on next
		// to it.
		auto menus = 0;
		auto windows = 0;
		const auto info = QFileInfo(path);
		for (const auto widget : QApplication::topLevelWidgets()) {
			if (widget == window.get() || !widget->isVisible()) {
				continue;
			}
			const auto menu = (dynamic_cast<Ui::PopupMenu*>(widget) != nullptr);
			if (!menu && !dynamic_cast<Ui::RpWindow*>(widget)) {
				continue;
			}
			widget->grab().save(info.dir().filePath(
				u"%1-%2%3.%4"_q.arg(
					info.completeBaseName(),
					menu ? u"menu"_q : u"window"_q,
					QString::number(menu ? ++menus : ++windows),
					info.suffix())));
		}
		QCoreApplication::quit();
	});
}

[[nodiscard]] int ChooseScale(int ratio) {
	const auto screen = QGuiApplication::primaryScreen();
	const auto dpi = screen->logicalDotsPerInch();
	const auto basePair = screen->handle()->logicalBaseDpi();
	const auto baseMiddle = (basePair.first + basePair.second) * 0.5;
	const auto screenExact = dpi / baseMiddle;
	const auto screenScale = int(base::SafeRound(screenExact * 20)) * 5;
	return std::clamp(
		screenScale,
		style::kScaleMin,
		style::MaxScaleForRatio(ratio));
}

} // namespace

int main(int argc, char *argv[]) {
	QCoreApplication::setApplicationName(Core::DataName());
	QCoreApplication::setApplicationVersion(u"" SHINGO_VERSION ""_q);
	QGuiApplication::setDesktopFileName(Core::AppId());

	// Like Telegram Desktop by default: whole device pixel ratios, which
	// our images and icons are made for. On a 125% Wayland screen Qt
	// then draws at 2x and the compositor scales the window down;
	// following the fraction would shrink every image, jagged.
	QApplication::setHighDpiScaleFactorRoundingPolicy(
		Qt::HighDpiScaleFactorRoundingPolicy::RoundPreferFloor);

	auto sandbox = Core::Sandbox(argc, argv);
	// Gone after the core and the instance check, so a restart starts the
	// next Shingo then.
	const auto restart = gsl::finally([&] { sandbox.startRestarted(); });
	// What a browser starts us with.
	const auto link = sandbox.arguments().value(1);
	auto instance = Core::SingleInstance(Core::WorkingDir(), link);
	if (!instance.first()) {
		return 0;
	}
	QApplication::setWindowIcon(Ui::LogoIcon());
	Window::InstallLauncher();
	auto processor = Ui::MainQueueProcessor();
	auto timers = base::ConcurrentTimerEnvironment();

	const auto ratio = std::clamp(qCeil(sandbox.devicePixelRatio()), 1, 3);
	style::SetDevicePixelRatio(ratio);
	// Telegram's interface scale, or the screen's.
	const auto chosen = Core::InterfaceScaleSetting();
	const auto scale = (chosen != style::kScaleAuto)
		? std::clamp(chosen, style::kScaleMin, style::MaxScaleForRatio(ratio))
		: ChooseScale(ratio);

	auto base = Core::BaseIntegration(argc, argv);
	base::Integration::Set(&base);

	auto ui = Core::UiIntegration();
	Ui::Integration::Set(&ui);

	Media::ClearTemporaryDir();
	auto service = Core::Service(Core::WorkingDir());
	if (!service.valid()) {
		qCritical() << "Could not start the Signal core in" << Core::WorkingDir();
		// Before any window of ours: the keychain may be locked, for one.
		auto error = service.startError();
		if (!error.isEmpty()) {
			error[0] = error[0].toUpper();
		}
		QMessageBox::critical(
			nullptr,
			Core::AppName(),
			u"%1 couldn't open your data.\n\n%2."_q.arg(
				Core::AppName(),
				error));
		return 1;
	}

	auto window = std::unique_ptr<Window::MainWindow>();
	const auto openLink = [&](const QString &opened) {
		const auto captcha = Window::CaptchaFromLink(opened);
		if (!captcha.isEmpty()) {
			service.answerCaptcha(captcha);
		}
	};
	openLink(link);
	instance.setShowCallback([&](const QString &opened) {
		openLink(opened);
		if (window) {
			Window::Activate(window.get());
		}
	});
	InvokeQueued(&sandbox, [&] {
		new Ui::Animations::Manager();
		// Icons size themselves by this, the rest by the manager's.
		style::SetScale(scale);
		style::StartManager(scale);
		Window::Theme::Start();
		Ui::Emoji::Init();

		window = std::make_unique<Window::MainWindow>(&service);
		window->show();

		ScheduleScreenshot(window.get());
	});

	const auto result = sandbox.exec();

	// Closing open layers animates, which needs a running event loop.
	sandbox.customEnterFromEventLoop([&] {
		window = nullptr;
	});
	return result;
}
