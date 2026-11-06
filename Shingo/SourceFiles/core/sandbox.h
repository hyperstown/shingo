// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/basic_types.h"

#include <QtWidgets/QApplication>
#include <QtCore/QAbstractNativeEventFilter>
#include <QtCore/QThread>

namespace Core {

class Sandbox final
	: public QApplication
	, private QAbstractNativeEventFilter {
	auto createEventNestingLevel() {
		incrementEventNestingLevel();
		return gsl::finally([=] { decrementEventNestingLevel(); });
	}

public:
	Sandbox(int &argc, char **argv);

	template <typename Callable>
	auto customEnterFromEventLoop(Callable &&callable) {
		registerEnterFromEventLoop();
		const auto wrap = createEventNestingLevel();
		return callable();
	}

	void postponeCall(FnMut<void()> &&callable);

	[[nodiscard]] rpl::producer<> widgetUpdateRequests() const;

	[[nodiscard]] static Sandbox &Instance() {
		return *static_cast<Sandbox*>(QCoreApplication::instance());
	}

	// What starts Shingo: the AppImage it runs from, if any, as the
	// binary inside is gone once the AppImage quits.
	[[nodiscard]] static QString ExecutablePath();

	// Quits, and starts Shingo again once the core is gone, like
	// Telegram's Core::Restart, as for a new interface scale.
	void restart();
	// Starts the next Shingo when restart() asked for it; main() calls it
	// after the core is gone, so the two never share the data directory.
	void startRestarted();

private:
	struct PostponedCall {
		int loopNestingLevel = 0;
		FnMut<void()> callable;
	};

	void checkForEmptyLoopNestingLevel();
	void processPostponedCalls(int level);
	void incrementEventNestingLevel();
	void decrementEventNestingLevel();
	void registerEnterFromEventLoop();

	bool notify(QObject *receiver, QEvent *e) override;
	bool nativeEventFilter(
		const QByteArray &eventType,
		void *message,
		native_event_filter_result *result) override;

	rpl::event_stream<> _widgetUpdateRequests;
	Qt::HANDLE _mainThreadId = QThread::currentThreadId();
	int _eventNestingLevel = 0;
	int _loopNestingLevel = 0;
	std::vector<int> _previousLoopNestingLevels;
	std::vector<PostponedCall> _postponedCalls;
	bool _restart = false;

};

} // namespace Core
