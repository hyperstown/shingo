// This file is part of Shingo, a native Signal client.
#include "core/sandbox.h"

#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/fields/masked_input_field.h"

#include <QtCore/QFileInfo>
#include <QtCore/QPointer>
#include <QtCore/QProcess>
#include <QtWidgets/QStyle>

namespace Core {
namespace {

// The desktop's style frames a text field that gets the focus from the
// keyboard (Breeze's Style::event, told by Qt of each new focus). Ours
// draw their focus themselves, so it isn't told of theirs; other fields,
// like a file dialog's, keep the frame.
[[nodiscard]] bool OwnFieldFocusForStyle(QObject *receiver, QEvent *e) {
	if (e->type() != QEvent::FocusIn || !qobject_cast<QStyle*>(receiver)) {
		return false;
	}
	const auto focused = QApplication::focusWidget();
	return focused
		&& (qobject_cast<Ui::MaskedInputField*>(focused)
			|| dynamic_cast<Ui::InputField*>(focused->parentWidget()));
}

} // namespace

Sandbox::Sandbox(int &argc, char **argv)
: QApplication(argc, argv) {
	installNativeEventFilter(this);
}

QString Sandbox::ExecutablePath() {
	const auto binary = applicationFilePath();
	const auto appimage = qEnvironmentVariable("APPIMAGE");

	// Apps started from another AppImage inherit its variables.
	const auto appdir = QFileInfo(qEnvironmentVariable("APPDIR"))
		.canonicalFilePath();
	return (!appimage.isEmpty()
		&& !appdir.isEmpty()
		&& binary.startsWith(appdir + '/'))
		? appimage
		: binary;
}

bool Sandbox::nativeEventFilter(
		const QByteArray &eventType,
		void *message,
		native_event_filter_result *result) {
	registerEnterFromEventLoop();
	return false;
}

void Sandbox::checkForEmptyLoopNestingLevel() {
	// _loopNestingLevel == _eventNestingLevel means that we had a
	// native event in a nesting loop that didn't get a notify() call
	// after. That means we already have exited the nesting loop and
	// there must not be any postponed calls with that nesting level.
	if (_loopNestingLevel == _eventNestingLevel) {
		Assert(_postponedCalls.empty()
			|| _postponedCalls.back().loopNestingLevel < _loopNestingLevel);
		Assert(!_previousLoopNestingLevels.empty());

		_loopNestingLevel = _previousLoopNestingLevels.back();
		_previousLoopNestingLevels.pop_back();
	}
}

void Sandbox::restart() {
	_restart = true;
	quit();
}

void Sandbox::startRestarted() {
	if (_restart) {
		// Without the link it may have been started to open.
		QProcess::startDetached(ExecutablePath(), QStringList());
	}
}

void Sandbox::postponeCall(FnMut<void()> &&callable) {
	Expects(callable != nullptr);
	Expects(_eventNestingLevel >= _loopNestingLevel);

	checkForEmptyLoopNestingLevel();
	_postponedCalls.push_back({
		_loopNestingLevel,
		std::move(callable)
	});
}

void Sandbox::processPostponedCalls(int level) {
	while (!_postponedCalls.empty()) {
		auto &last = _postponedCalls.back();
		if (last.loopNestingLevel != level) {
			break;
		}
		auto taken = std::move(last);
		_postponedCalls.pop_back();
		taken.callable();
	}
}

void Sandbox::incrementEventNestingLevel() {
	++_eventNestingLevel;
}

void Sandbox::decrementEventNestingLevel() {
	Expects(_eventNestingLevel >= _loopNestingLevel);

	if (_eventNestingLevel == _loopNestingLevel) {
		_loopNestingLevel = _previousLoopNestingLevels.back();
		_previousLoopNestingLevels.pop_back();
	}
	const auto processTillLevel = _eventNestingLevel - 1;
	processPostponedCalls(processTillLevel);
	checkForEmptyLoopNestingLevel();
	_eventNestingLevel = processTillLevel;

	Ensures(_eventNestingLevel >= _loopNestingLevel);
}

void Sandbox::registerEnterFromEventLoop() {
	Expects(_eventNestingLevel >= _loopNestingLevel);

	if (_eventNestingLevel > _loopNestingLevel) {
		_previousLoopNestingLevels.push_back(_loopNestingLevel);
		_loopNestingLevel = _eventNestingLevel;
	}
}

bool Sandbox::notify(QObject *receiver, QEvent *e) {
	if (QThread::currentThreadId() != _mainThreadId) {
		return QApplication::notify(receiver, e);
	}

	const auto wrap = createEventNestingLevel();
	if (e->type() == QEvent::UpdateRequest) {
		const auto weak = QPointer<QObject>(receiver);
		_widgetUpdateRequests.fire({});
		if (!weak) {
			return true;
		}
	} else if (OwnFieldFocusForStyle(receiver, e)) {
		return true;
	}
	return QApplication::notify(receiver, e);
}

rpl::producer<> Sandbox::widgetUpdateRequests() const {
	return _widgetUpdateRequests.events();
}

} // namespace Core

namespace crl {

rpl::producer<> on_main_update_requests() {
	return Core::Sandbox::Instance().widgetUpdateRequests();
}

} // namespace crl
