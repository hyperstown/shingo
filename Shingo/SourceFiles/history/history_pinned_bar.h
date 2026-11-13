// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"
#include "ui/abstract_button.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class GenericBox;
class IconButton;
} // namespace Ui

namespace History {

// What a message says in a line, for the pinned bar and its box.
[[nodiscard]] QString PinPreview(
	not_null<Data::Session*> session,
	const Data::Message &message);

// Signal-Desktop's PinMessageDialog: for how long to pin, as seconds or 0
// for good, saying so when it replaces the oldest pin.
void PinMessageBox(
	not_null<Ui::GenericBox*> box,
	bool replacesOldest,
	Fn<void(int seconds)> pin);

// The chat's pinned messages over it, like Telegram's pinned bar: one at
// a time with a line of as many parts as there are pins. A click shows
// the message and moves on to the next pin; the cross unpins it.
class PinnedBar final : public Ui::AbstractButton {
public:
	PinnedBar(QWidget *parent, not_null<Data::Session*> session);

	void setPins(std::vector<Data::PinnedMessage> pins);
	void setCanUnpin(bool can);
	[[nodiscard]] bool empty() const;

	// The message to scroll to.
	[[nodiscard]] rpl::producer<int64> jumpRequests() const;
	[[nodiscard]] rpl::producer<Data::Message> unpinRequests() const;

protected:
	void paintEvent(QPaintEvent *e) override;
	void resizeEvent(QResizeEvent *e) override;

private:
	const not_null<Data::Session*> _session;
	std::vector<Data::PinnedMessage> _pins;
	int _index = 0;
	not_null<Ui::IconButton*> _unpin;
	rpl::event_stream<int64> _jumpRequests;
	rpl::event_stream<Data::Message> _unpinRequests;

};

} // namespace History
