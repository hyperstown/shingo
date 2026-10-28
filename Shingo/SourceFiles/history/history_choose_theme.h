// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/rp_widget.h"

namespace Ui {
class IconButton;
class RoundButton;
} // namespace Ui

namespace History {

// Telegram's "Select theme" under a chat: the themes as tiny chats, one
// card for none, and the way to a wallpaper of the chat's own.
class ChooseTheme final : public Ui::RpWidget {
public:
	// `applied` is the chat's theme now, empty for none.
	ChooseTheme(QWidget *parent, const QString &applied);

	// The theme to try in the chat, empty for none.
	[[nodiscard]] rpl::producer<QString> chosen() const;
	[[nodiscard]] rpl::producer<QString> applyRequests() const;
	[[nodiscard]] rpl::producer<> wallpaperRequests() const;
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
	rpl::variable<QString> _chosen;
	std::vector<Entry> _entries;
	not_null<Ui::RpWidget*> _list;
	not_null<Ui::RpWidget*> _cards;
	not_null<Ui::IconButton*> _close;
	not_null<Ui::RoundButton*> _apply;
	not_null<Ui::RoundButton*> _wallpaper;
	std::optional<QPoint> _pressPosition;
	std::optional<QPoint> _dragStart;
	int _dragStartLeft = 0;
	QString _pressed;
	bool _pressedEntry = false;
	rpl::event_stream<QString> _applyRequests;
	rpl::event_stream<> _closeRequests;

};

} // namespace History
