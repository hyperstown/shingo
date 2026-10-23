// This file is part of Shingo, a native Signal client.
#include "core/core_service.h"
#include "core/integrations.h"
#include "core/sandbox.h"
#include "media/media_prepare.h"
#include "window/main_window.h"
#include "window/window_theme.h"
#include "base/call_delayed.h"
#include "base/concurrent_timer.h"
#include "base/invoke_queued.h"
#include "ui/effects/animations.h"
#include "ui/logo.h"
#include "ui/main_queue_processor.h"
#include "ui/emoji_config.h"
#include "ui/style/style_core_scale.h"

#include <QtGui/QMouseEvent>
#include <QtGui/QScreen>
#include <QtCore/qmath.h>

#include <qpa/qplatformscreen.h>

namespace {

constexpr auto kScreenshotDelay = crl::time(1500);

// Development aid: SHINGO_SCREENSHOT=file renders the window to an image
// and quits, SHINGO_SCREENSHOT_CLICK=x,y[;x,y...] clicks there first, one
// click per delay.
void Click(not_null<QWidget*> window, QPoint point) {
	const auto target = window->childAt(point);
	if (!target) {
		return;
	}
	const auto local = target->mapFrom(window, point);
	for (const auto type : {
		QEvent::MouseMove,
		QEvent::MouseButtonPress,
		QEvent::MouseButtonRelease,
	}) {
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

void ScheduleScreenshot(not_null<QWidget*> window) {
	const auto path = qEnvironmentVariable("SHINGO_SCREENSHOT");
	if (path.isEmpty()) {
		return;
	}
	auto delay = kScreenshotDelay;
	const auto clicks = qEnvironmentVariable("SHINGO_SCREENSHOT_CLICK")
		.split(';', Qt::SkipEmptyParts);
	for (const auto &click : clicks) {
		const auto coordinates = click.split(',');
		if (coordinates.size() != 2) {
			continue;
		}
		const auto point = QPoint(
			coordinates[0].toInt(),
			coordinates[1].toInt());
		base::call_delayed(delay, window, [=] { Click(window, point); });
		delay += kScreenshotDelay;
	}
	base::call_delayed(delay + kScreenshotDelay, window, [=] {
		window->grab().save(path);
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
	QCoreApplication::setApplicationName(u"Shingo"_q);
	QCoreApplication::setApplicationVersion(u"" SHINGO_VERSION ""_q);
	QGuiApplication::setDesktopFileName(u"shingo"_q);

	auto sandbox = Core::Sandbox(argc, argv);
	QApplication::setWindowIcon(Ui::LogoIcon());
	auto processor = Ui::MainQueueProcessor();
	auto timers = base::ConcurrentTimerEnvironment();

	const auto ratio = std::clamp(qCeil(sandbox.devicePixelRatio()), 1, 3);
	style::SetDevicePixelRatio(ratio);
	const auto scale = ChooseScale(ratio);

	auto base = Core::BaseIntegration(argc, argv);
	base::Integration::Set(&base);

	auto ui = Core::UiIntegration();
	Ui::Integration::Set(&ui);

	Media::ClearTemporaryDir();
	auto service = Core::Service(Core::WorkingDir());
	if (!service.valid()) {
		qCritical() << "Could not start the Signal core in" << Core::WorkingDir();
		return 1;
	}

	auto window = std::unique_ptr<Window::MainWindow>();
	InvokeQueued(&sandbox, [&] {
		new Ui::Animations::Manager();
		style::StartManager(scale);
		Window::Theme::Start();
		Ui::Emoji::Init();

		window = std::make_unique<Window::MainWindow>(&service);
		window->show();

		ScheduleScreenshot(window.get());
	});

	const auto result = sandbox.exec();
	window = nullptr;
	return result;
}
