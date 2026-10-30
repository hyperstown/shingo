// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/timer.h"
#include "base/weak_ptr.h"

class QCborMap;
struct ShingoCalls;

namespace Calls {

// For trying calls without a phone (SHINGO_FAKE_CALL_PEER): a second
// endpoint in this process stands in for the other side. It answers our
// calls after a moment and sends a moving test picture, or calls us
// itself. Signaling goes straight between the two instead of through the
// core.
class FakePeer final : public base::has_weak_ptr {
public:
	// `deliver` takes signaling for our endpoint, as a received_signal
	// command without the peer.
	FakePeer(QString selfId, Fn<void(QCborMap)> deliver);
	~FakePeer();

	[[nodiscard]] bool valid() const;
	// Our endpoint's send_signal event.
	void receive(const QCborMap &signal);
	// Calls us after a moment.
	void startCall(bool video);
	// Lets our calls ring without an answer.
	void setAnswering(bool answering);

private:
	static void Wake(void *context);

	void processEvents();
	void handleEvent(const QCborMap &event);
	void send(const QCborMap &command);
	void sendFrame();

	const QString _selfId;
	const Fn<void(QCborMap)> _deliver;
	ShingoCalls *_calls = nullptr;
	int64 _callId = 0;
	// It calls us rather than answering.
	bool _calling = false;
	bool _answering = true;
	base::Timer _frameTimer;
	int _frame = 0;

};

} // namespace Calls
