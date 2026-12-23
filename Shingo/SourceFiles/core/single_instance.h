// This file is part of Shingo, a native Signal client.
#pragma once

#include <QtNetwork/QLocalServer>

namespace Core {

// One Shingo for a data directory, like Telegram Desktop's Sandbox: a
// second one asks the first to show its window, with the launcher's
// activation token so Wayland lets it come forward, and quits. Two would
// share the database, the sessions in it and the files to send.
class SingleInstance final {
public:
	explicit SingleInstance(const QString &workingDir);

	// False when another Shingo has the directory, and was asked to show.
	[[nodiscard]] bool first() const;

	void setShowCallback(Fn<void()> callback);

private:
	void accept();

	QLocalServer _server;
	Fn<void()> _show;
	bool _first = false;

};

} // namespace Core
