// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/integration.h"
#include "ui/integration.h"

namespace Core {

class BaseIntegration final : public base::Integration {
public:
	using Integration::Integration;

	void enterFromEventLoop(FnMut<void()> &&method) override;
	bool logSkipDebug() override;
	void logMessageDebug(const QString &message) override;
	void logMessage(const QString &message) override;

};

class UiIntegration final : public Ui::Integration {
public:
	void postponeCall(FnMut<void()> &&callable) override;
	void registerLeaveSubscription(not_null<QWidget*> widget) override;
	void unregisterLeaveSubscription(not_null<QWidget*> widget) override;
	QString emojiCacheFolder() override;
	QString openglCheckFilePath() override;
	QString angleBackendFilePath() override;
	void touchCounterIncrement() override;
	int touchCounterNow() override;

private:
	int _touchCounter = 0;

};

[[nodiscard]] QString WorkingDir();

} // namespace Core
