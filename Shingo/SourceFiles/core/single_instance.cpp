// This file is part of Shingo, a native Signal client.
#include "core/single_instance.h"

#include <QtCore/QCryptographicHash>
#include <QtNetwork/QLocalSocket>

namespace Core {
namespace {

constexpr auto kConnectTimeout = 1000;

// Longer than one that's quitting takes to close its data.
constexpr auto kAnswerTimeout = 10000;

constexpr auto kTries = 3;

constexpr auto kToken = "XDG_ACTIVATION_TOKEN:";
constexpr auto kOpen = "OPEN:";
constexpr auto kShow = "SHOW;";
constexpr auto kShown = "SHOWN;";

enum class Asked {
	NoOne,
	Shown,
	Quit,
};

[[nodiscard]] QString ServerName(const QString &workingDir) {
	const auto hash = QCryptographicHash::hash(
		workingDir.toUtf8(),
		QCryptographicHash::Sha256).toHex().left(32);
	return u"shingo-"_q + QString::fromLatin1(hash);
}

[[nodiscard]] Asked AskToShow(const QString &name, const QString &link) {
	auto socket = QLocalSocket();
	socket.setSocketOptions(QLocalSocket::AbstractNamespaceOption);
	socket.connectToServer(name);
	if (!socket.waitForConnected(kConnectTimeout)) {
		return Asked::NoOne;
	}
	auto request = QByteArray();
	if (const auto token = qgetenv("XDG_ACTIVATION_TOKEN"); !token.isEmpty()) {
		request += kToken + token.toBase64() + ';';
	}
	if (!link.isEmpty()) {
		request += kOpen + link.toUtf8().toBase64() + ';';
	}
	socket.write(request + kShow);
	// One that's quitting closes the socket instead of answering, once its
	// data is closed. One still connected is busy, as when it waits for the
	// keychain, and shows its window when it's done.
	return (socket.waitForReadyRead(kAnswerTimeout)
		|| socket.state() == QLocalSocket::ConnectedState)
		? Asked::Shown
		: Asked::Quit;
}

} // namespace

SingleInstance::SingleInstance(
		const QString &workingDir,
		const QString &link) {
	// In Linux's abstract namespace, which leaves no file behind.
	_server.setSocketOptions(QLocalServer::AbstractNamespaceOption);
	QObject::connect(&_server, &QLocalServer::newConnection, [=] {
		accept();
	});

	const auto name = ServerName(workingDir);
	for (auto i = 0; i != kTries && !_first; ++i) {
		if (AskToShow(name, link) == Asked::Shown) {
			return;
		}
		// Unless another one started at the same moment and has it.
		_first = _server.listen(name);
	}
	if (!_first) {
		// Starting is better than doing nothing at all.
		qWarning() << "Can't tell whether Shingo runs already:"
			<< _server.errorString();
		_first = true;
	}
}

bool SingleInstance::first() const {
	return _first;
}

void SingleInstance::setShowCallback(Fn<void(QString)> callback) {
	_show = std::move(callback);
}

void SingleInstance::accept() {
	while (const auto socket = _server.nextPendingConnection()) {
		const auto request = std::make_shared<QByteArray>();
		QObject::connect(socket, &QLocalSocket::readyRead, socket, [=] {
			*request += socket->readAll();
			if (!request->endsWith(kShow)) {
				return;
			}
			auto link = QString();
			for (const auto &command : request->split(';')) {
				if (command.startsWith(kToken)) {
					// Qt activates the window with it, once.
					qputenv(
						"XDG_ACTIVATION_TOKEN",
						QByteArray::fromBase64(
							command.mid(qstrlen(kToken))));
				} else if (command.startsWith(kOpen)) {
					link = QString::fromUtf8(QByteArray::fromBase64(
						command.mid(qstrlen(kOpen))));
				}
			}
			if (_show) {
				_show(link);
			}
			socket->write(kShown);
		});
		QObject::connect(
			socket,
			&QLocalSocket::disconnected,
			socket,
			&QObject::deleteLater);
	}
}

} // namespace Core
