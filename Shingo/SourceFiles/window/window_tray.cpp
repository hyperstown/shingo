// This file is part of Shingo, a native Signal client.
#include "window/window_tray.h"

#include "base/event_filter.h"
#include "core/flavor.h"
#include "core/settings.h"
#include "ui/painter.h"

#include <QtDBus/QDBusConnection>
#include <QtDBus/QDBusMessage>
#include <QtGui/QPalette>
#include <QtSvg/QSvgRenderer>
#include <QtWidgets/QApplication>
#include <QtWidgets/QMenu>
#include <QtWidgets/QSystemTrayIcon>
#include "styles/palette.h"
#include "styles/style_basic.h"

namespace Window {
namespace {

const auto kLauncherPath = u"/com/canonical/unity/launcherentry/shingo"_q;

// Text darker than this means a light panel.
constexpr auto kLightPanelText = 128;

// The taskbar learns about a launcher entry we just wrote a moment after
// we start, and drops counts for entries it doesn't know yet.
constexpr auto kLauncherRetryDelay = crl::time(5000);

// The white lighthouse outline, in the desktop's text color where that
// is dark, so that it shows on light panels too.
[[nodiscard]] QImage Shape(int size) {
	static auto renderer = QSvgRenderer(u":/gui/art/shingo-shape.svg"_q);
	auto result = QImage(
		QSize(size, size),
		QImage::Format_ARGB32_Premultiplied);
	result.fill(Qt::transparent);
	auto p = QPainter(&result);
	renderer.render(&p, QRectF(0, 0, size, size));
	const auto text = QGuiApplication::palette().color(QPalette::WindowText);
	if (text.lightness() < kLightPanelText) {
		p.setCompositionMode(QPainter::CompositionMode_SourceIn);
		p.fillRect(result.rect(), text);
	}
	return result;
}

// The shape with a badge for the unread count, like Telegram's tray icon.
[[nodiscard]] QPixmap TrayPixmap(int size, int count) {
	auto image = Shape(size);
	{
		auto p = QPainter(&image);
		auto hq = PainterHighQualityEnabler(p);
		if (count > 0) {
			const auto text = (count > 99)
				? u"99+"_q
				: QString::number(count);
			auto font = st::semiboldFont->f;
			font.setPixelSize(std::max(size * 9 / 22, 7));
			const auto metrics = QFontMetrics(font);
			const auto height = std::max(size * 13 / 22, metrics.height());
			const auto width = std::max(
				metrics.horizontalAdvance(text) + height / 2,
				height);
			const auto badge = QRect(
				size - width,
				size - height,
				width,
				height);
			p.setPen(Qt::NoPen);
			p.setBrush(st::trayCounterBg);
			p.drawRoundedRect(badge, height / 2., height / 2.);
			p.setFont(font);
			p.setPen(st::trayCounterFg);
			p.drawText(badge, text, QTextOption(Qt::AlignCenter));
		}
	}
	return QPixmap::fromImage(image);
}

} // namespace

Tray::Tray(not_null<QWidget*> window, Fn<void()> quit)
: _window(window)
, _quit(std::move(quit))
, _launcherRetry([=] { updateLauncherCount(); }) {
	_launcherRetry.callOnce(kLauncherRetryDelay);
	updateShown();
	Core::SettingsChanges(
	) | rpl::on_next([=] {
		updateShown();
	}, _lifetime);
}

Tray::~Tray() = default;

bool Tray::available() const {
	return QSystemTrayIcon::isSystemTrayAvailable();
}

bool Tray::shown() const {
	return _icon != nullptr;
}

void Tray::updateShown() {
	const auto show = available() && Core::TrayIconSetting();
	if (show && !_icon) {
		createIcon();
	} else if (!show && _icon) {
		_icon = nullptr;
		_menu = nullptr;
	}
}

void Tray::createIcon() {
	_icon = std::make_unique<QSystemTrayIcon>();
	_menu = std::make_unique<QMenu>();
	_menu->addAction(u"Open "_q + Core::AppName(), [=] { Activate(_window); });
	_menu->addAction(u"Quit"_q, _quit);
	_icon->setContextMenu(_menu.get());
	_icon->setToolTip(Core::AppName());
	QObject::connect(
		_icon.get(),
		&QSystemTrayIcon::activated,
		[=](QSystemTrayIcon::ActivationReason reason) {
			if (reason == QSystemTrayIcon::Trigger) {
				toggleWindow();
			}
		});
	refreshIcon();
	_icon->show();

	base::install_event_filter(_icon.get(), qApp, [=](not_null<QEvent*> e) {
		if (e->type() == QEvent::ApplicationPaletteChange) {
			refreshIcon();
		}
		return base::EventFilterResult::Continue;
	});
}

void Tray::setUnreadCount(int count) {
	if (_unreadCount == count) {
		return;
	}
	_unreadCount = count;
	refreshIcon();
	updateLauncherCount();
}

void Tray::refreshIcon() {
	if (!_icon) {
		return;
	}
	auto icon = QIcon();
	for (const auto size : { 16, 22, 24, 32, 48, 64 }) {
		icon.addPixmap(TrayPixmap(size, _unreadCount));
	}
	_icon->setIcon(icon);
}

void Tray::toggleWindow() {
	if (_window->isVisible() && _window->isActiveWindow()) {
		_window->hide();
	} else {
		Activate(_window);
	}
}

void Tray::updateLauncherCount() {
	auto signal = QDBusMessage::createSignal(
		kLauncherPath,
		u"com.canonical.Unity.LauncherEntry"_q,
		u"Update"_q);
	signal << (u"application://"_q + Core::AppId() + u".desktop"_q)
		<< QVariantMap{
			{ u"count"_q, qint64(_unreadCount) },
			{ u"count-visible"_q, _unreadCount > 0 },
		};
	QDBusConnection::sessionBus().send(signal);
}

void Activate(not_null<QWidget*> window) {
	if (window->isMinimized()) {
		window->showNormal();
	} else {
		window->show();
	}
	window->raise();
	window->activateWindow();
}

} // namespace Window
