// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/rp_widget.h"
#include "window/window_chat_theme.h"

namespace Ui {
class IconButton;
class RoundButton;
} // namespace Ui

namespace History {

// A chat color as a tiny chat over `wallpaper`; null for Telegram's.
[[nodiscard]] QImage ChatColorPreview(
	const Window::Theme::ChatTheme *theme,
	const Window::Theme::Wallpaper &wallpaper);

// Telegram's theme panel under a chat for Signal's chat color: the
// colors as tiny chats over the chat's wallpaper, one card for the
// default chat color. The wallpaper is chosen apart, as in Signal.
class ChooseTheme final : public Ui::RpWidget {
public:
	// `applied` is the chat's color theme now, empty for none.
	ChooseTheme(
		QWidget *parent,
		const QString &applied,
		Window::Theme::Wallpaper wallpaper);

	// The colors to try in the chat, empty for the default.
	[[nodiscard]] rpl::producer<QString> chosen() const;
	[[nodiscard]] rpl::producer<QString> applyRequests() const;
	[[nodiscard]] rpl::producer<> closeRequests() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;
	void keyPressEvent(QKeyEvent *e) override;

private:
	struct Entry {
		QString emoji; // Empty for none.
		QImage preview;
		QRect geometry;
	};

	void setupList();
	void setupButtons();
	void preparePreviews();
	void paintEntry(QPainter &p, const Entry &entry);
	void scrollTo(int left);
	[[nodiscard]] Entry *entryAt(QPoint position);

	const QString _applied;
	const Window::Theme::Wallpaper _wallpaper;
	rpl::variable<QString> _chosen;
	std::vector<Entry> _entries;
	not_null<Ui::RpWidget*> _list;
	not_null<Ui::RpWidget*> _cards;
	not_null<Ui::IconButton*> _close;
	not_null<Ui::RoundButton*> _apply;
	std::optional<QPoint> _pressPosition;
	std::optional<QPoint> _dragStart;
	int _dragStartLeft = 0;
	QString _pressed;
	bool _pressedEntry = false;
	rpl::event_stream<QString> _applyRequests;
	rpl::event_stream<> _closeRequests;

};

} // namespace History
