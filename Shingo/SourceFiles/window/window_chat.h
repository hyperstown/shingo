// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "base/unique_qptr.h"
#include "ui/widgets/rp_window.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class BoxContent;
class LayerStackWidget;
} // namespace Ui

namespace Window {

class CardTitle;
class ChatColumns;

// A chat in a window of its own, like Telegram's "Open in new window":
// the chat and its info, without the chat list.
class ChatWindow final : public Ui::RpWindow {
public:
	ChatWindow(not_null<Data::Session*> session, const QString &id);
	~ChatWindow();

	[[nodiscard]] const QString &conversationId() const;
	// It was closed and can go.
	[[nodiscard]] rpl::producer<> closeRequests() const;
	// The chat's call button, or a video call from its menu.
	[[nodiscard]] rpl::producer<bool> callRequests() const;

protected:
	void closeEvent(QCloseEvent *e) override;

private:
	void showConversation(const QString &id);
	void updateTitle();
	void showBox(object_ptr<Ui::BoxContent> box);
	void ensureLayerCreated();

	const not_null<Data::Session*> _session;
	const std::unique_ptr<CardTitle> _title;
	const not_null<ChatColumns*> _chat;
	QString _id;
	base::unique_qptr<Ui::LayerStackWidget> _layer;
	QPointer<QWidget> _focusBeforeLayer;
	rpl::event_stream<> _closeRequests;

};

} // namespace Window
