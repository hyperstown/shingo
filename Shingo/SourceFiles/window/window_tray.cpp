// This file is part of Shingo, a native Signal client.
#include "window/window_tray.h"

#include "ui/logo.h"
#include "ui/painter.h"

#include <QtDBus/QDBusConnection>
#include <QtDBus/QDBusMessage>
#include <QtWidgets/QApplication>
#include <QtWidgets/QMenu>
#include <QtWidgets/QSystemTrayIcon>
#include "styles/palette.h"
#include "styles/style_basic.h"

namespace Window {
namespace {

const auto kLauncherPath = u"/com/canonical/unity/launcherentry/shingo"_q;

// The logo with a badge for the unread count, like Telegram's tray icon.
[[nodiscard]] QPixmap TrayPixmap(int size, int count) {
	auto image = QImage(
		QSize(size, size),
		QImage::Format_ARGB32_Premultiplied);
	image.fill(Qt::transparent);
	{
		auto p = QPainter(&image);
		auto hq = PainterHighQualityEnabler(p);
		auto logo = Ui::Logo(size);
		logo.setDevicePixelRatio(1.);
		p.drawImage(QRect(0, 0, size, size), logo);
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
: _window(window) {
	if (!QSystemTrayIcon::isSystemTrayAvailable()) {
		return;
	}
	_icon = std::make_unique<QSystemTrayIcon>();
	_menu = std::make_unique<QMenu>();
	_menu->addAction(u"Open Shingo"_q, [=] { Activate(_window); });
	_menu->addAction(u"Quit"_q, std::move(quit));
	_icon->setContextMenu(_menu.get());
	_icon->setToolTip(QCoreApplication::applicationName());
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
}

Tray::~Tray() = default;

bool Tray::available() const {
	return _icon != nullptr;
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
	signal << u"application://shingo.desktop"_q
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
