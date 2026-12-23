// This file is part of Shingo, a native Signal client.
#include "window/main_window.h"

#include "calls/calls_box.h"
#include "calls/calls_instance.h"
#include "contacts/contacts_box.h"
#include "contacts/new_group_box.h"
#include "core/core_service.h"
#include "core/flavor.h"
#include "core/settings.h"
#include "info/info_my_profile.h"
#include "intro/intro_link.h"
#include "intro/intro_transfer.h"
#include "window/session_widget.h"
#include "window/window_captcha.h"
#include "window/window_main_menu.h"
#include "window/window_settings_box.h"
#include "window/window_theme.h"
#include "window/window_title.h"
#include "window/window_tray.h"
#include "ui/layers/generic_box.h"
#include "ui/layers/box_content.h"
#include "ui/layers/layer_widget.h"
#include "ui/toast/toast.h"
#include "ui/ui_utility.h"
#include <QtWidgets/QApplication>
#include "styles/palette.h"
#include "styles/style_shingo.h"

namespace Window {

MainWindow::MainWindow(not_null<Core::Service*> service)
: _service(service)
, _title(std::make_unique<CardTitle>(this))
, _tray(std::make_unique<Tray>(this, [=] { quit(); })) {
	setTitle(Core::AppName());
	// Logging out of the desktop has to close us even with the tray.
	QObject::connect(
		qApp,
		&QGuiApplication::commitDataRequest,
		[=] { _quitting = true; });
	setMinimumSize(st::windowMinSize);
	resize(st::windowDefaultSize);

	body()->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = QPainter(body());
		Theme::FillPanel(p, body(), clip, st::windowBg);
	}, body()->lifetime());

	style::PaletteChanged(
	) | rpl::on_next([=] {
		update();
	}, lifetime());

	_service->stateValue(
	) | rpl::on_next([=](Core::State state) {
		switch (state) {
		case Core::State::Starting:
			showContent(nullptr);
			break;
		case Core::State::Relinking:
			Activate(this);
			[[fallthrough]];
		case Core::State::NeedsLinking: {
			auto link = object_ptr<Intro::LinkWidget>(body(), _service);
			const auto raw = link.data();
			_title->spaceValue(
			) | rpl::on_next([=](TitleControlsSpace space) {
				raw->setTitleControlsSkip(space.left);
			}, raw->lifetime());
			showContent(std::move(link));
		} break;
		case Core::State::Transferring:
			showContent(object_ptr<Intro::TransferWidget>(
				body(),
				_service,
				[=](object_ptr<Ui::BoxContent> box) {
					showBox(std::move(box));
				}));
			break;
		case Core::State::Linked: {
			auto session = object_ptr<SessionWidget>(
				body(),
				_service,
				[=](object_ptr<Ui::BoxContent> box) {
					showBox(std::move(box));
				});
			session->mainMenuRequests(
			) | rpl::on_next([=] {
				showMainMenu();
			}, session->lifetime());
			session->unreadCountValue(
			) | rpl::on_next([=](int count) {
				setUnreadCount(count);
			}, session->lifetime());
			const auto raw = session.data();
			_title->spaceValue(
			) | rpl::on_next([=](TitleControlsSpace space) {
				raw->setTitleControlsSpace(space);
			}, session->lifetime());
			_session = session.data();
			showContent(std::move(session));
		} break;
		}
	}, lifetime());

	_service->errors(
	) | rpl::on_next([=](const QString &text) {
		Ui::Toast::Show(body(), text);
	}, lifetime());

	_service->captchaStateValue(
	) | rpl::on_next([=](Core::CaptchaState state) {
		using State = Core::CaptchaState;
		if (state == State::Needed) {
			showCaptcha();
		} else if (state == State::Solved || state == State::Failed) {
			// Another one may be needed while this box closes.
			_captcha = nullptr;
			Ui::Toast::Show(body(), (state == State::Solved)
				? u"Verification complete."_q
				: u"Verification failed. Please retry later."_q);
		}
	}, lifetime());
}

MainWindow::~MainWindow() = default;

void MainWindow::closeEvent(QCloseEvent *e) {
	if (!_quitting && _tray->shown()) {
		e->ignore();
		hide();
		return;
	}
	RpWindow::closeEvent(e);
	// Like Telegram, closing the window quits, even when chat windows are
	// open, which Qt would keep running for.
	if (e->isAccepted() && !_quitting) {
		quit();
	}
}

void MainWindow::quit() {
	_quitting = true;
	QApplication::quit();
}

void MainWindow::setUnreadCount(int count) {
	setTitle(count
		? u"%1 (%2)"_q.arg(Core::AppName()).arg(count)
		: Core::AppName());
	_tray->setUnreadCount(count);
}

void MainWindow::showSettings() {
	ensureLayerCreated();
	_layer->showBox(
		Box(SettingsBox, _tray->available(), _session
			? _service.get()
			: nullptr, _session
			? _session->calls()->devices().get()
			: nullptr, SettingsActions{
			.showBox = [=](object_ptr<Ui::BoxContent> box) {
				showBox(std::move(box));
			},
			.showProfile = _session
				? Fn<void()>([=] { showMyProfile(true); })
				: nullptr,
		}),
		Ui::LayerOption::CloseOther,
		anim::type::normal);
}

void MainWindow::showBox(object_ptr<Ui::BoxContent> box) {
	ensureLayerCreated();
	_layer->showBox(
		std::move(box),
		Ui::LayerOption::KeepOther,
		anim::type::normal);
}

void MainWindow::showCaptcha() {
	if (_captcha || _service->state() != Core::State::Linked) {
		return;
	}
	auto box = Box(CaptchaBox, _service);
	_captcha = box.data();
	showBox(std::move(box));
	// The message may be from another window of ours.
	if (const auto active = QApplication::activeWindow()) {
		if (active != this) {
			Activate(this);
		}
	}
}

void MainWindow::showMainMenu() {
	ensureLayerCreated();
	_layer->showMainMenu(
		object_ptr<MainMenu>(body(), _service, MainMenuActions{
			.profile = [=] { showMyProfile(); },
			.newGroup = [=] { showNewGroup(); },
			.contacts = [=] { showContacts(); },
			.calls = [=] { showCalls(); },
			.savedMessages = [=] { openSavedMessages(); },
			.settings = [=] { showSettings(); },
			.showBox = [=](object_ptr<Ui::BoxContent> box) {
				showBox(std::move(box));
			},
		}),
		anim::type::normal);
}

void MainWindow::showMyProfile(bool fromSettings) {
	showBox(Box(Info::MyProfileBox, _service, fromSettings));
}

void MainWindow::showNewGroup() {
	if (const auto session = _session.data()) {
		showBox(Box(Contacts::NewGroupBox, session->session(), [=](
				object_ptr<Ui::BoxContent> box) {
			showBox(std::move(box));
		}));
	}
}

void MainWindow::showContacts() {
	const auto session = _session.data();
	if (!session) {
		return;
	}
	const auto weak = _session;
	showBox(Box(
		Contacts::ContactsBox,
		session->session(),
		[=](const QString &id) {
			if (const auto strong = weak.data()) {
				strong->showConversation(id);
			}
		}));
}

void MainWindow::showCalls() {
	const auto session = _session.data();
	if (!session) {
		return;
	}
	const auto weak = _session;
	showBox(Box(
		Calls::CallsBox,
		session->session(),
		session->calls(),
		[=](const QString &id) {
			if (const auto strong = weak.data()) {
				strong->showConversation(id);
			}
		}));
}

void MainWindow::openSavedMessages() {
	if (_layer) {
		_layer->hideAll(anim::type::normal);
	}
	if (const auto session = _session.data()) {
		session->showConversation(_service->account().aci);
	}
}

void MainWindow::ensureLayerCreated() {
	if (_layer) {
		return;
	}
	_focusBeforeLayer = focusWidget();
	_layer = base::make_unique_q<Ui::LayerStackWidget>(
		body(),
		[] { return Ui::ShowPtr(); });
	_layer->hideFinishEvents(
	) | rpl::filter([=] {
		return _layer != nullptr; // The last one is sent from destructor.
	}) | rpl::on_next([=] {
		destroyLayer();
	}, _layer->lifetime());
	body()->sizeValue(
	) | rpl::on_next([=](QSize size) {
		_layer->setGeometry(QRect(QPoint(), size));
	}, _layer->lifetime());
	_layer->show();
}

void MainWindow::destroyLayer() {
	const auto focused = _layer && Ui::InFocusChain(_layer.get());
	base::take(_layer) = nullptr;
	if (focused && _focusBeforeLayer) {
		_focusBeforeLayer->setFocus();
	}
}

void MainWindow::showContent(object_ptr<Ui::RpWidget> content) {
	// Boxes are about what was shown.
	destroyLayer();
	_content = std::move(content);
	if (!_content) {
		return;
	}
	_content->setParent(body());
	MarkTitleArea(_content.data(), TitleArea::Full);
	body()->sizeValue(
	) | rpl::on_next([=](QSize size) {
		_content->setGeometry(QRect(QPoint(), size));
	}, _content->lifetime());
	_content->show();
	_title->raise();
}

} // namespace Window
