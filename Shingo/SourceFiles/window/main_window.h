// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "base/unique_qptr.h"
#include "ui/widgets/rp_window.h"

namespace Core {
class Service;
} // namespace Core

namespace Ui {
class BoxContent;
class LayerStackWidget;
} // namespace Ui

namespace Window {

class CardTitle;
class SessionWidget;
class Tray;

class MainWindow final : public Ui::RpWindow {
public:
	explicit MainWindow(not_null<Core::Service*> service);
	~MainWindow();

	void showMainMenu();
	void showBox(object_ptr<Ui::BoxContent> box);

protected:
	void closeEvent(QCloseEvent *e) override;

private:
	void showSettings();
	void openSavedMessages();
	void showContacts();
	void showCalls();
	// From Settings it goes back to them.
	void showMyProfile(bool fromSettings = false);
	void showNewGroup();
	void showCaptcha();
	void setUnreadCount(int count);
	void quit();

	void showContent(object_ptr<Ui::RpWidget> content);
	void ensureLayerCreated();
	void destroyLayer();

	const not_null<Core::Service*> _service;
	const std::unique_ptr<CardTitle> _title;
	object_ptr<Ui::RpWidget> _content = { nullptr };
	QPointer<SessionWidget> _session;
	base::unique_qptr<Ui::LayerStackWidget> _layer;
	QPointer<QWidget> _focusBeforeLayer;
	QPointer<Ui::BoxContent> _captcha;
	std::unique_ptr<Tray> _tray;
	bool _quitting = false;

};

} // namespace Window
