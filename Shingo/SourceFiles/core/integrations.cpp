// This file is part of Shingo, a native Signal client.
#include "core/integrations.h"

#include "core/sandbox.h"

#include <QtCore/QStandardPaths>

namespace Core {

void BaseIntegration::enterFromEventLoop(FnMut<void()> &&method) {
	Sandbox::Instance().customEnterFromEventLoop(std::move(method));
}

bool BaseIntegration::logSkipDebug() {
	return true;
}

void BaseIntegration::logMessageDebug(const QString &message) {
}

void BaseIntegration::logMessage(const QString &message) {
	qInfo().noquote() << message;
}

void UiIntegration::postponeCall(FnMut<void()> &&callable) {
	Sandbox::Instance().postponeCall(std::move(callable));
}

void UiIntegration::registerLeaveSubscription(not_null<QWidget*> widget) {
}

void UiIntegration::unregisterLeaveSubscription(not_null<QWidget*> widget) {
}

QString UiIntegration::emojiCacheFolder() {
	return WorkingDir() + u"cache/emoji"_q;
}

QString UiIntegration::openglCheckFilePath() {
	return WorkingDir() + u"opengl_crash_check"_q;
}

QString UiIntegration::angleBackendFilePath() {
	return WorkingDir() + u"angle_backend"_q;
}

void UiIntegration::touchCounterIncrement() {
	++_touchCounter;
}

bool UiIntegration::handleUrlClick(
		const QString &url,
		const QVariant &context) {
	return _urlHandler && _urlHandler(url);
}

void UiIntegration::setUrlHandler(Fn<bool(const QString &url)> handler) {
	_urlHandler = std::move(handler);
}

int UiIntegration::touchCounterNow() {
	return _touchCounter;
}

QString WorkingDir() {
	static const auto result = QStandardPaths::writableLocation(
		QStandardPaths::AppDataLocation) + '/';
	return result;
}

} // namespace Core
