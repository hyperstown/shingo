// This file is part of Shingo, a native Signal client.
#include "history/history_widget.h"

#include "chat_helpers/dictionaries_box.h"
#include "chat_helpers/emoji_panel.h"
#include "chat_helpers/spelling.h"
#include "core/core_service.h"
#include "core/settings.h"
#include "calls/calls_instance.h"
#include "data/data_session.h"
#include "data/data_text.h"
#include "base/event_filter.h"
#include "export/export_box.h"
#include "history/history_chat_actions.h"
#include "history/history_choose_theme.h"
#include "history/history_contact_box.h"
#include "history/history_send_files_box.h"
#include "history/history_forward_box.h"
#include "history/history_jump_down.h"
#include "history/history_list.h"
#include "history/history_edit_history_box.h"
#include "history/history_mentions.h"
#include "history/history_pinned_bar.h"
#include "history/history_poll_box.h"
#include "history/history_voice_record.h"
#include "info/info_safety_box.h"
#include "intro/intro_link.h"
#include "media/media_files.h"
#include "media/media_player.h"
#include "media/media_prepare.h"
#include "media/media_viewer.h"
#include "window/window_chat_theme.h"
#include "window/window_theme.h"
#include "window/window_title.h"
#include "window/window_wallpaper_box.h"
#include "ui/layers/generic_box.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/icon_button_with_text.h"
#include "ui/widgets/menu/menu_add_action_callback.h"
#include "ui/widgets/menu/menu_add_action_callback_factory.h"
#include "ui/widgets/popup_menu.h"
#include "ui/widgets/shadow.h"
#include "ui/text/text_utilities.h"
#include "ui/mute_menu.h"
#include "ui/format.h"
#include "ui/masked_image.h"
#include "ui/timer_menu.h"
#include "ui/typing_dots.h"
#include "ui/toast/toast.h"
#include "ui/widgets/checkbox.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/scroll_area.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include <QtCore/QDir>
#include <QtCore/QFile>
#include <QtCore/QMimeData>
#include <QtCore/QUuid>
#include <QtCore/QBuffer>
#include <QtGui/QImageReader>
#include <QtGui/QPainterPath>
#include <QtWidgets/QFileDialog>
#include <QtWidgets/QTextEdit>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_chat_helpers.h"
#include "styles/style_history.h"
#include "styles/style_layers.h"
#include "styles/style_widgets.h"

namespace History {
namespace {

// A resized chat redraws its wallpaper once the resizing stops.
constexpr auto kBackgroundRefreshDelay = crl::time(150);

// Signal-Desktop's Timeline tells what was read this often, and this long
// after the window becomes active.
constexpr auto kReadInterval = crl::time(500);
constexpr auto kReadAfterActive = crl::time(1000);

constexpr auto kJumpDownDuration = crl::time(150);

// Signal-Desktop looks for a link this long after typing stops.
constexpr auto kLinkPreviewDelay = crl::time(200);

// Signal's default limit for deleting a message for everyone, from
// Signal-Desktop's ts/util/getDeleteMaxAgeMs.dom.ts.
constexpr auto kDeleteForEveryoneMaxAge = int64(24 * 60 * 60 * 1000);
// Signal-Desktop's global.pinnedMessageLimit default.
constexpr auto kMaxPinnedMessages = 3;

// The longest text that goes, Signal-Desktop's
// MAX_BODY_ATTACHMENT_BYTE_LENGTH from ts/util/longAttachment.std.ts.
constexpr auto kMaxTextBytes = 64 * 1024;

// What Signal-Desktop's media picker accepts, from
// ts/util/GoogleChrome.std.ts.
[[nodiscard]] QString MediaFilter() {
	return u"Photos and videos "
		"(*.jpg *.jpeg *.png *.apng *.gif *.webp *.avif *.bmp *.ico "
		"*.mp4 *.webm *.ogv)"_q;
}

[[nodiscard]] QString MusicFilter() {
	return u"Music (*.mp3 *.m4a *.aac *.ogg *.oga *.opus *.flac *.wav)"_q;
}

[[nodiscard]] bool HasUnread(const Data::Conversation &conversation) {
	return (conversation.unread > 0)
		|| (conversation.unreadReactions > 0)
		|| (conversation.unreadEdits > 0);
}

// Why only others write in a group we're not about to join.
[[nodiscard]] QString ReadOnlyText(const Data::Conversation &conversation) {
	return conversation.ended
		? u"You can't send messages because the group has ended."_q
		: (conversation.invited || conversation.requesting)
		? QString()
		: conversation.left
		? u"You can't send messages to this group because you're no longer a member."_q
		: (conversation.announcementsOnly && !conversation.admin)
		? u"Only admins can send messages."_q
		: QString();
}

[[nodiscard]] QString Status(const Data::Conversation &conversation) {
	if (conversation.group) {
		if (conversation.ended) {
			return u"This group has ended"_q;
		} else if (conversation.invited) {
			return u"You were invited"_q;
		} else if (conversation.requesting) {
			return u"Request to join pending"_q;
		} else if (conversation.left) {
			return u"You are not a member"_q;
		}
		return (conversation.members == 1)
			? u"1 member"_q
			: u"%1 members"_q.arg(conversation.members);
	}
	return (conversation.phone != conversation.title)
		? conversation.phone
		: QString();
}

// The picture as a small rounded square, for the bar over the field.
[[nodiscard]] QImage PrepareThumbnail(const QString &path) {
	const auto side = st::historyQuoteThumbSize;
	auto shape = QPainterPath();
	shape.addRoundedRect(
		QRectF(0, 0, side, side),
		st::historyQuoteThumbRadius,
		st::historyQuoteThumbRadius);
	const auto ratio = style::DevicePixelRatio();
	const auto pixels = QSize(side, side) * ratio;
	auto data = Media::ReadFile(path);
	auto buffer = QBuffer(&data);
	auto reader = QImageReader(&buffer);
	reader.setAutoTransform(true);
	const auto image = reader.read();
	if (image.isNull()) {
		return QImage();
	}
	const auto scaled = image.scaled(
		pixels,
		Qt::KeepAspectRatioByExpanding,
		Qt::SmoothTransformation);
	auto result = QImage(pixels, QImage::Format_ARGB32_Premultiplied);
	result.fill(Qt::transparent);
	{
		auto p = QPainter(&result);
		p.drawImage(
			(pixels.width() - scaled.width()) / 2,
			(pixels.height() - scaled.height()) / 2,
			scaled);
	}
	result.setDevicePixelRatio(ratio);
	return Ui::MaskedImage(std::move(result), shape);
}

// Like Signal-Desktop's findLinks: the links in the text, but not the one
// being typed, which the caret is in before the end of the text.
[[nodiscard]] std::vector<QString> FindLinks(
		const QString &text,
		std::optional<int> caret = std::nullopt) {
	auto links = TextWithEntities{ text };
	TextUtilities::ParseEntities(links, TextParseLinks);
	auto result = std::vector<QString>();
	for (const auto &entity : links.entities) {
		if (entity.type() != EntityType::Url) {
			continue;
		}
		const auto from = entity.offset();
		const auto till = from + entity.length();
		const auto typing = caret
			&& !(till == text.size() && *caret == text.size())
			&& (from <= *caret && *caret <= till);
		if (!typing) {
			result.push_back(text.mid(from, entity.length()));
		}
	}
	return result;
}

// Above and below the field, so that a line of text is centered on the
// buttons beside it, and more lines grow the composer upwards.
[[nodiscard]] int FieldVerticalSkip() {
	const auto line = st::historyComposeField.style.font->height;
	return std::max((st::historySend.height - line) / 2, 0);
}

} // namespace

Widget::Widget(
	QWidget *parent,
	not_null<Data::Session*> session,
	Fn<void(object_ptr<Ui::BoxContent>)> showBox)
: RpWidget(parent)
, _session(session)
, _showBox(std::move(showBox))
, _topBar(Ui::CreateChild<Ui::RpWidget>(this))
, _topBarShadow(Window::Theme::CreateEdgeShadow(
	this,
	Window::Theme::EdgeShadowSide::Bottom))
, _titleButton(Ui::CreateChild<Ui::AbstractButton>(_topBar.get()))
, _title(Ui::CreateChild<Ui::FlatLabel>(
	_topBar.get(),
	QString(),
	st::historyTopBarTitle))
, _status(Ui::CreateChild<Ui::FlatLabel>(
	_topBar.get(),
	QString(),
	st::historyTopBarStatus))
, _typingDots(Ui::CreateChild<Ui::RpWidget>(_topBar.get()))
, _infoToggle(Ui::CreateChild<Ui::IconButton>(
	_topBar.get(),
	st::historyTopBarInfo))
, _searchButton(Ui::CreateChild<Ui::IconButton>(
	_topBar.get(),
	st::historyTopBarSearch))
, _callButton(Ui::CreateChild<Ui::IconButton>(
	_topBar.get(),
	st::historyTopBarCall))
, _groupCallBar(Ui::CreateChild<Ui::RpWidget>(this))
, _groupCallTitle(Ui::CreateChild<Ui::FlatLabel>(
	_groupCallBar.get(),
	u"Group call"_q,
	st::historyTopBarTitle))
, _groupCallStatus(Ui::CreateChild<Ui::FlatLabel>(
	_groupCallBar.get(),
	QString(),
	st::historyTopBarStatus))
, _groupCallJoin(Ui::CreateChild<Ui::RoundButton>(
	_groupCallBar.get(),
	rpl::single(u"Join"_q),
	st::historyGroupCallJoin))
, _pinnedBar(Ui::CreateChild<PinnedBar>(this, session))
, _menuToggle(Ui::CreateChild<Ui::IconButton>(
	_topBar.get(),
	st::historyTopBarMenu))
, _scroll(Ui::CreateChild<Ui::ScrollArea>(this))
, _scrollFade(Ui::CreateChild<Ui::RpWidget>(this))
, _readTimer([=] { readSeen(); })
, _jumpDown(Ui::CreateChild<JumpDownButton>(_scroll.get()))
, _dock(Ui::CreateChild<Ui::RpWidget>(this))
, _topDock(Ui::CreateChild<Ui::RpWidget>(this))
, _dockShadow(st::historyComposeShadow)
, _composer(Ui::CreateChild<Ui::RpWidget>(this))
, _attach(Ui::CreateChild<Ui::IconButton>(_composer.get(), st::historyAttach))
, _field(Ui::CreateChild<Ui::InputField>(
	_composer.get(),
	st::historyComposeField,
	Ui::InputField::Mode::MultiLine,
	rpl::single(u"Message"_q)))
, _timer(Ui::CreateChild<Ui::IconButtonWithText>(
	_composer.get(),
	st::historyMessagesTTL))
, _emoji(Ui::CreateChild<ChatHelpers::EmojiButton>(
	_composer.get(),
	st::historyAttachEmoji))
, _send(Ui::CreateChild<SendButton>(_composer.get()))
, _unblock(Ui::CreateChild<Ui::FlatButton>(
	_composer.get(),
	u"Unblock"_q,
	st::historyUnblock))
, _relink(Ui::CreateChild<Ui::FlatButton>(
	_composer.get(),
	u"Link Shingo again"_q,
	st::historyRelink))
, _request(Ui::CreateChild<Ui::RpWidget>(_composer.get()))
, _requestText(Ui::CreateChild<Ui::FlatLabel>(
	_request.get(),
	QString(),
	st::historyRequestText))
, _requestBlock(Ui::CreateChild<Ui::FlatButton>(
	_request.get(),
	u"Block"_q,
	st::historyUnblock))
, _requestDelete(Ui::CreateChild<Ui::FlatButton>(
	_request.get(),
	u"Delete"_q,
	st::historyUnblock))
, _requestAccept(Ui::CreateChild<Ui::FlatButton>(
	_request.get(),
	u"Accept"_q,
	st::historyRequestAccept))
, _editBar(Ui::CreateChild<Ui::RpWidget>(this))
, _editCancel(Ui::CreateChild<Ui::IconButton>(
	_editBar.get(),
	st::historyReplyCancel))
, _previewBar(Ui::CreateChild<Ui::RpWidget>(this))
, _previewCancel(Ui::CreateChild<Ui::IconButton>(
	_previewBar.get(),
	st::historyReplyCancel))
, _linkPreviewTimer([=] { checkLinkPreview(); })
, _backgroundTimer([=] { refreshBackground(); }) {
	style::PaletteChanged(
	) | rpl::on_next([=] {
		refreshTheme();
		refreshBackground();
	}, lifetime());
	Window::Theme::ChatWallpaperChanges(
	) | rpl::filter([=](const QString &id) {
		return id.isEmpty() || (id == _id);
	}) | rpl::on_next([=] {
		refreshTheme();
	}, lifetime());
	_blur = Core::BlurSetting();
	Core::SettingsChanges(
	) | rpl::filter([=] {
		return (_blur != Core::BlurSetting());
	}) | rpl::on_next([=] {
		_blur = Core::BlurSetting();
		refreshBlur();
		update();
	}, lifetime());

	setupTopBar();
	setupTopDock();
	setupScrollFade();
	setupJumpDown();
	setupDock();
	setupComposer();
	setupEditBar();
	setupLinkPreview();
	setupMentions();

	_session->service()->conversationCleared(
	) | rpl::filter([=](const QString &id) {
		return (id == _id);
	}) | rpl::on_next([=] {
		cancelEditing();
		cancelReplying();
		createList();
		updateGeometry();
	}, lifetime());

	_session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return (conversation.id == _id);
	}) | rpl::on_next([=](const Data::Conversation &conversation) {
		if (conversation.untrusted.empty()) {
			_approvedSafety.clear();
		}
		askAboutHeldUp();
		updateTitle();
		_pinnedBar->setCanUnpin(canPin());
	}, lifetime());
	setupPinnedBar();

	base::install_event_filter(this, window(), [=](not_null<QEvent*> e) {
		if (e->type() == QEvent::WindowActivate) {
			askAboutHeldUp();
			_readTimer.callOnce(kReadAfterActive);
		}
		return base::EventFilterResult::Continue;
	});
	shownValue(
	) | rpl::filter(rpl::mappers::_1) | rpl::on_next([=] {
		checkSeen();
	}, lifetime());

	_scroll->scrollTopValue(
	) | rpl::on_next([=](int top) {
		if (_list) {
			_list->setVisibleTopBottom(top, top + _scroll->height());
		}
	}, lifetime());

	sizeValue(
	) | rpl::on_next([=] {
		updateGeometry();
		_backgroundTimer.callOnce(kBackgroundRefreshDelay);
	}, lifetime());

	showConversation(QString());
}

void Widget::setupTopBar() {
	_infoToggle->setClickedCallback([=] {
		_infoToggleRequests.fire({});
	});
	_titleButton->setClickedCallback([=] {
		_infoToggleRequests.fire({});
	});
	_searchButton->setClickedCallback([=] {
		_searchRequests.fire({});
	});
	_menuToggle->setClickedCallback([=] {
		showMenu();
	});
	_callButton->setClickedCallback([=] {
		_callRequests.fire(false);
	});
	_groupCallJoin->setTextTransform(Ui::RoundButtonTextTransform::ToUpper);
	_groupCallJoin->setClickedCallback([=] {
		_callRequests.fire(false);
	});
	_groupCallBar->hide();
	_title->setAttribute(Qt::WA_TransparentForMouseEvents);
	_status->setAttribute(Qt::WA_TransparentForMouseEvents);
	_typingDots->setAttribute(Qt::WA_TransparentForMouseEvents);
	_typingDots->resize(
		Ui::TypingDotsWidth(),
		st::historyTopBarStatus.style.font->height);
	_typingDots->hide();
	_typingDots->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(_typingDots);
		Ui::PaintTypingDots(
			p,
			st::windowActiveTextFg,
			0,
			st::historyTopBarStatus.style.font->ascent,
			crl::now());
	}, _typingDots->lifetime());
	_typingAnimation.init([=] { _typingDots->update(); });
	_session->typing().changes(
	) | rpl::filter([=](const QString &id) {
		return (id == _id);
	}) | rpl::on_next([=] {
		updateStatus();
		updateGeometry();
	}, lifetime());
	_titleButton->setCursor(style::cur_pointer);
}

void Widget::showMenu() {
	const auto conversation = _session->conversation(_id);
	if (!conversation) {
		return;
	}
	_menu = base::make_unique_q<Ui::PopupMenu>(this, st::historyChatMenu);
	_menuToggle->setForceRippled(true);
	_menu->setDestroyedCallback(crl::guard(this, [=] {
		_menuToggle->setForceRippled(false);
	}));
	const auto addAction = Ui::Menu::CreateAddActionCallback(_menu.get());
	const auto service = _session->service();
	const auto id = _id;
	if (!_callButton->isHidden()) {
		addAction(u"Video call"_q, [=] {
			_callRequests.fire(true);
		}, &st::historyMenuIconVideoCall);
	}
	if (_session->isSelf(id)) {
	} else if (conversation->muted) {
		addAction(u"Unmute notifications"_q, [=] {
			service->setMutedUntil(id, 0);
		}, &st::historyMenuIconUnmute);
	} else {
		addAction({
			.text = u"Mute notifications"_q,
			.icon = &st::historyMenuIconMute,
			.fillSubmenu = [=](not_null<Ui::PopupMenu*> menu) {
				Ui::FillMuteMenu(menu, [=](uint64 until) {
					service->setMutedUntil(id, until);
				});
			},
		});
		addAction({ .isSeparator = true });
	}
	const auto session = _session;
	const auto showBox = _showBox;
	addAction(u"Set Wallpaper"_q, [=] {
		showBox(Box(Window::WallpaperBox, id));
	}, &st::historyMenuIconWallpaper);
	addAction(u"Export chat history"_q, [=] {
		showBox(Box(Export::SettingsBox, session, id, [=] {
			showBox(Box(Export::ProgressBox, session, id));
		}));
	}, &st::historyMenuIconExport);
	addAction(u"Clear history"_q, [=] {
		confirmClearHistory();
	}, &st::historyMenuIconClear);
	if (conversation->group && (!conversation->left || conversation->invited)) {
		addAction({
			.text = u"Leave group"_q,
			.handler = [=] { ConfirmLeaveGroup(session, id, showBox); },
			.icon = &st::historyMenuIconLeave,
			.isAttention = true,
		});
	}
	addAction({
		.text = u"Delete chat"_q,
		.handler = [=] { confirmDeleteChat(); },
		.icon = &st::historyMenuIconDeleteChat,
		.isAttention = true,
	});
	_menu->setForcedOrigin(Ui::PanelAnimation::Origin::TopRight);
	const auto position = _topBar->mapToGlobal(QPoint(
		_topBar->width()
			+ st::historyTopBarMenuPosition.x()
			+ Ui::BoxShadow::ExtendFor(_menu->st().shadow).right(),
		st::historyTopBarMenuPosition.y()));
	_menu->popup(Ui::PopupMenu::ConstrainToParentScreen(_menu.get(), position));
}

void Widget::confirmClearHistory() {
	ConfirmClearHistory(_session, _id, _showBox);
}

void Widget::confirmDeleteChat() {
	const auto id = _id;
	const auto weak = QPointer<Widget>(this);
	ConfirmDeleteChat(_session, id, _showBox, [=] {
		if (weak && weak->_id == id) {
			weak->_closeRequests.fire({});
		}
	});
}

void Widget::showChooseTheme() {
	if (_chooseTheme || _id.isEmpty()) {
		return;
	}
	_chooseTheme = base::make_unique_q<ChooseTheme>(
		this,
		Window::Theme::ChatThemeEmoji(_id),
		Window::Theme::ChatBackgroundFor(_id));
	const auto raw = _chooseTheme.get();
	// The panel can't go away while it tells us something.
	const auto hideLater = [=] {
		crl::on_main(this, [=] { hideChooseTheme(); });
	};
	raw->chosen(
	) | rpl::on_next([=](const QString &emoji) {
		_themePreview = emoji;
		refreshTheme();
	}, raw->lifetime());
	raw->applyRequests(
	) | rpl::on_next([=](const QString &emoji) {
		Window::Theme::SetChatThemeEmoji(_id, emoji);
		hideLater();
	}, raw->lifetime());
	raw->closeRequests(
	) | rpl::on_next(hideLater, raw->lifetime());
	raw->show();
	raw->setFocus();
	updateGeometry();
}

void Widget::hideChooseTheme() {
	if (!_chooseTheme) {
		return;
	}
	_chooseTheme = nullptr;
	_themePreview = std::nullopt;
	refreshTheme();
	updateGeometry();
}

void Widget::refreshTheme() {
	using namespace Window::Theme;
	const auto theme = ChatThemeFor(
		_themePreview.value_or(ChatThemeEmoji(_id)));
	if (_list) {
		_list->setBubbleColors(theme
			? std::make_optional(OutgoingBubbleColors(*theme))
			: std::nullopt);
	}
	// Colors being tried show over the chat's wallpaper as it is.
	auto wallpaper = ChatBackgroundFor(_id);
	if (wallpaper != _wallpaper) {
		_wallpaper = std::move(wallpaper);
		refreshBackground();
	}
	if (_list) {
		_list->setServiceBg(WallpaperServiceBg(_wallpaper));
	}
}

void Widget::setupTopDock() {
	// Like a Mac app's toolbar, the header moves the window; a click on
	// it opens the info, so a double click doesn't maximize.
	Window::MarkTitleArea(this, Window::TitleArea::Full);
	Window::MarkTitleArea(_topBar, Window::TitleArea::Full);
	_topBar->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = QPainter(_topBar);
		Window::Theme::FillPanel(p, _topBar, clip, st::topBarBg);
	}, _topBar->lifetime());
	// Over the messages, which go on behind them.
	_topBarShadow->raise();
	_topDock->setAttribute(Qt::WA_TransparentForMouseEvents);
	_topDock->raise();
	_topBar->raise();
	_groupCallBar->raise();
	_pinnedBar->raise();
	_topDock->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(_topDock);
		const auto radius = st::historyComposeDockRadius;
		for (const auto &rect : _topCards) {
			const auto card = rect.translated(-_topDock->pos());
			_dockShadow.paint(p, card, radius);
			Window::Theme::FillRoundedPanel(
				p,
				_topDock,
				card,
				radius,
				st::topBarBg);
			Window::Theme::PaintCardOutline(p, card, radius);
		}
	}, _topDock->lifetime());
}

void Widget::setTitleControlsSkip(int left, int right) {
	if (_titleControlsLeft != left || _titleControlsRight != right) {
		_titleControlsLeft = left;
		_titleControlsRight = right;
		updateGeometry();
	}
}

void Widget::setInsets(int left, int right) {
	if (_leftInset != left || _rightInset != right) {
		_leftInset = left;
		_rightInset = right;
		updateGeometry();
		update();
	}
}

void Widget::setupDock() {
	_dock->setAttribute(Qt::WA_TransparentForMouseEvents);
	_dock->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(_dock);
		const auto card = _card.translated(-_dock->pos());
		const auto radius = st::historyComposeDockRadius;
		_dockShadow.paint(p, card, radius);
		Window::Theme::FillRoundedPanel(
			p,
			_dock,
			card,
			radius,
			st::historyComposeAreaBg);
		Window::Theme::PaintCardOutline(p, card, radius);
	}, _dock->lifetime());
}

void Widget::setupComposer() {
	_composer->paintRequest(
	) | rpl::on_next([=](QRect clip) {
		auto p = QPainter(_composer);
		const auto conversation = _session->conversation(_id);
		if (conversation && _request->isHidden() && _unblock->isHidden()) {
			p.setFont(st::normalFont);
			p.setPen(st::historyComposeAreaFgService);
			p.drawText(
				_composer->rect(),
				ReadOnlyText(*conversation),
				QTextOption(Qt::AlignCenter));
		}
	}, _composer->lifetime());

	// It's opaque only in themes without a backdrop, which can change.
	_field->setAttribute(Qt::WA_OpaquePaintEvent, false);
	_field->setSubmitSettings(Ui::InputField::SubmitSettings::Enter);
	// Only what Signal has: no underline, quotes or links.
	_field->setMarkdownReplacesEnabled(rpl::single(Ui::MarkdownEnabledState{
		Ui::MarkdownEnabled{
			.tagsSubset = {
				Ui::InputField::kTagBold,
				Ui::InputField::kTagItalic,
				Ui::InputField::kTagStrikeOut,
				Ui::InputField::kTagCode,
				Ui::InputField::kTagPre,
				Ui::InputField::kTagSpoiler,
			},
		},
	}));
	Spelling::InitField(_field, [showBox = _showBox] {
		showBox(Box(Spelling::ManageDictionariesBox));
	});
	_field->submits(
	) | rpl::on_next([=] {
		send();
	}, _field->lifetime());
	_field->changes(
	) | rpl::on_next([=] {
		updateSendType();
		// Only what the user types, not a draft put back or a clear.
		if (_field->hasFocus() && !_field->empty() && !_id.isEmpty()) {
			_session->typing().bump(_id);
		}
	}, _field->lifetime());
	updateSendType();
	_send->recordStarts(
	) | rpl::on_next([=](QPoint pressPosition) {
		startRecording(pressPosition);
	}, _send->lifetime());
	_send->recordMoves(
	) | rpl::on_next([=](QPoint global) {
		if (_recordBar) {
			_recordBar->moveCursor(global);
		}
	}, _send->lifetime());
	_send->recordStops(
	) | rpl::on_next([=](QPoint global) {
		if (_recordBar) {
			_recordBar->releaseCursor(global);
		}
	}, _send->lifetime());
	_field->heightChanges(
	) | rpl::on_next([=] {
		updateGeometry();
	}, _field->lifetime());
	// Like Telegram's bar, which unblocks right away.
	_unblock->setClickedCallback([=] {
		_session->service()->setBlocked(_id, false);
	});
	_relink->setClickedCallback([=] {
		_showBox(Box(Intro::RelinkBox, _session->service()));
	});
	_session->service()->connectionStateValue(
	) | rpl::map([](Data::ConnectionState state) {
		return (state == Data::ConnectionState::Unlinked);
	}) | rpl::distinct_until_changed(
	) | rpl::skip(1) | rpl::on_next([=] {
		cancelEditing();
		cancelReplying();
		updateTitle();
	}, _relink->lifetime());
	_requestAccept->setClickedCallback([=] {
		_session->service()->answerMessageRequest(
			_id,
			Core::MessageRequestAnswer::Accept);
	});
	const auto reject = [=](bool deleting) {
		const auto id = _id;
		const auto weak = QPointer<Widget>(this);
		ConfirmRejectRequest(_session, id, deleting, _showBox, [=] {
			if (weak && weak->_id == id) {
				weak->_closeRequests.fire({});
			}
		});
	};
	_requestBlock->setClickedCallback([=] { reject(false); });
	_requestDelete->setClickedCallback([=] {
		const auto conversation = _session->conversation(_id);
		if (conversation && conversation->requesting) {
			ConfirmCancelJoinRequest(_session, _id, _showBox);
		} else {
			reject(true);
		}
	});
	_send->setClickedCallback([=] {
		send();
	});
	_attach->setClickedCallback([=] {
		showAttachMenu();
	});
	_timer->setClickedCallback([=] {
		showTimerMenu();
	});

	using EmojiPanel = ChatHelpers::EmojiPanel;
	_emojiPanel = base::make_unique_q<EmojiPanel>(
		this,
		EmojiPanel::Mode::Hover);
	_emojiPanel->attachTo(_emoji);
	_emojiPanel->chosen(
	) | rpl::on_next([=](EmojiPtr emoji) {
		Ui::InsertEmojiAtCursor(_field->textCursor(), emoji);
	}, _emojiPanel->lifetime());
	_emoji->setClickedCallback([=] {
		_emojiPanel->showAnimated();
	});
	_field->setMimeDataHook([=](
			not_null<const QMimeData*> data,
			Ui::InputField::MimeAction action) {
		if (action == Ui::InputField::MimeAction::Check) {
			return bool(Media::FilesFromMimeData(data));
		}
		return sendMimeData(data);
	});
	setAcceptDrops(true);
}

// Group members to mention, from the group's info; again when the group
// changes how many it has.
void Widget::setupMentions() {
	_mentions = base::make_unique_q<MentionsPanel>(this, _session, _field);
	const auto service = _session->service();
	service->infoLoaded(
	) | rpl::filter([=](const Data::ConversationInfo &info) {
		const auto conversation = _session->conversation(_id);
		return (info.conversationId == _id)
			&& conversation
			&& conversation->group;
	}) | rpl::on_next([=](const Data::ConversationInfo &info) {
		_mentionMembers = int(info.members.size());
		_mentions->setMembers(info.members
			| ranges::views::transform(&Data::GroupMember::id)
			| ranges::to_vector);
	}, lifetime());
	_session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return (conversation.id == _id)
			&& conversation.group
			&& (conversation.members != _mentionMembers);
	}) | rpl::on_next([=] {
		_mentionMembers = -1;
		service->loadInfo(_id);
	}, lifetime());
}

void Widget::setupEditBar() {
	_editBar->hide();
	_editCancel->setClickedCallback([=] {
		cancelEditing();
		cancelReplying();
	});
	_editBar->paintRequest(
	) | rpl::on_next([=] {
		auto p = Painter(_editBar);
		const auto width = _editBar->width();
		if (!_previewBar->isHidden()) {
			const auto skip = st::historyComposeDockSeparatorSkip;
			p.fillRect(
				skip,
				0,
				width - 2 * skip,
				st::lineWidth,
				st::shadowFg);
		}
		const auto message = _editing ? &*_editing : _replyTo ? &*_replyTo : nullptr;
		if (!message) {
			return;
		}
		const auto &icon = _editing ? st::historyEditIcon : st::historyReplyIcon;
		icon.paint(p, st::historyReplyIconPosition, width);
		const auto left = st::historyReplySkip;
		const auto available = std::max(
			width - left - _editCancel->width(),
			0);
		const auto title = _editing
			? u"Edit message"_q
			: u"Reply to %1"_q.arg(_session->isSelf(message->author)
				? u"yourself"_q
				: _session->name(message->author));
		const auto text = message->viewOnce
			? Data::ViewOnceLabel(*message)
			: !message->body.isEmpty()
			? Data::PlainText(
				_session,
				Data::MessageText(*message),
				true).simplified()
			: message->attachments.empty()
			? QString()
			: u"Attachment"_q;
		p.setFont(st::semiboldFont);
		p.setPen(st::windowActiveTextFg);
		p.drawTextLeft(
			left,
			st::historyEditTitleTop,
			width,
			st::semiboldFont->elided(title, available));
		p.setFont(st::normalFont);
		p.setPen(st::historyComposeAreaFg);
		p.drawTextLeft(
			left,
			st::historyEditTextTop,
			width,
			st::normalFont->elided(text, available));
	}, _editBar->lifetime());

	_field->cancelled(
	) | rpl::filter([=] {
		return _editing || _replyTo;
	}) | rpl::on_next([=] {
		cancelEditing();
		cancelReplying();
	}, _field->lifetime());

	// Up in an empty field edits our last message, like in Telegram.
	base::install_event_filter(this, _field->rawTextEdit(), [=](not_null<QEvent*> e) {
		if (e->type() != QEvent::KeyPress) {
			return base::EventFilterResult::Continue;
		}
		const auto key = static_cast<QKeyEvent*>(e.get());
		const auto up = (key->key() == Qt::Key_Up)
			&& (key->modifiers() == Qt::NoModifier)
			&& !_editing
			&& _list
			&& _field->getLastText().isEmpty();
		if (up) {
			if (const auto message = _list->lastEditable()) {
				startEditing(*message);
				return base::EventFilterResult::Cancel;
			}
		}
		return base::EventFilterResult::Continue;
	});
}

void Widget::refreshEditBar() {
	_editBar->setVisible(_editing || _replyTo);
	_editBar->update();
	_previewBar->setVisible(_linkPreview.has_value());
	_previewBar->update();
	_composer->update();
	updateGeometry();
}

// Like Telegram's bar over the field while writing a link: its title and
// description, or that it's loading.
void Widget::paintLinkPreview(QPainter &p, int width) {
	st::historyLinkIcon.paint(p, st::historyReplyIconPosition, width);
	auto left = st::historyReplySkip;
	if (!_linkPreview->thumbnail.isNull()) {
		const auto size = st::historyQuoteThumbSize;
		p.drawImage(
			left,
			(st::historyReplyHeight - size) / 2,
			_linkPreview->thumbnail);
		left += size + st::historyQuoteThumbSkip;
	}
	const auto available = std::max(width - left - _previewCancel->width(), 0);
	const auto &data = _linkPreview->data;
	const auto title = _linkPreview->loading
		? u"Link Preview"_q
		: !data.title.isEmpty()
		? data.title
		: QUrl(_linkPreview->url).host();
	const auto text = _linkPreview->loading
		? u"Loading..."_q
		: !data.description.isEmpty()
		? data.description.simplified()
		: _linkPreview->url;
	p.setFont(st::semiboldFont);
	p.setPen(st::windowActiveTextFg);
	p.drawText(
		QRect(left, st::historyEditTitleTop, available, st::semiboldFont->height),
		Qt::AlignLeft | Qt::AlignTop,
		st::semiboldFont->elided(title, available));
	p.setFont(st::normalFont);
	p.setPen(st::historyComposeAreaFg);
	p.drawText(
		QRect(left, st::historyEditTextTop, available, st::normalFont->height),
		Qt::AlignLeft | Qt::AlignTop,
		st::normalFont->elided(text, available));
}

void Widget::setupLinkPreview() {
	_previewBar->hide();
	_previewBar->paintRequest(
	) | rpl::on_next([=] {
		auto p = Painter(_previewBar);
		const auto width = _previewBar->width();
		if (_linkPreview) {
			paintLinkPreview(p, width);
		}
	}, _previewBar->lifetime());
	_previewCancel->setClickedCallback([=] {
		if (_linkPreview) {
			_linkPreviewExcluded.emplace(_linkPreview->url);
			clearLinkPreview();
		}
	});

	_field->changes(
	) | rpl::on_next([=] {
		_linkPreviewTimer.callOnce(kLinkPreviewDelay);
	}, _field->lifetime());
	rpl::merge(
		Core::SettingsChanges(),
		_session->service()->phoneSettingsValue() | rpl::to_empty
	) | rpl::on_next([=] {
		checkLinkPreview();
	}, lifetime());

	_session->service()->linkPreviewFetched(
	) | rpl::filter([=](const Core::FetchedLinkPreview &fetched) {
		return _linkPreview
			&& _linkPreview->loading
			&& (_linkPreview->url == fetched.url);
	}) | rpl::on_next([=](const Core::FetchedLinkPreview &fetched) {
		if (!fetched.found) {
			_linkPreviewExcluded.emplace(fetched.url);
			clearLinkPreview();
			return;
		}
		// The picture is re-encoded off the UI thread, like photos.
		crl::async([=, weak = base::make_weak(this)] {
			auto image = fetched.image.isEmpty()
				? std::nullopt
				: Media::PrepareLinkPreviewImage(
					fetched.image,
					fetched.imageType);
			if (!fetched.image.isEmpty()) {
				QFile::remove(fetched.image);
			}
			auto thumbnail = image
				? PrepareThumbnail(image->path)
				: QImage();
			crl::on_main(weak, [=, thumbnail = std::move(thumbnail)] {
				const auto still = _linkPreview
					&& _linkPreview->loading
					&& (_linkPreview->url == fetched.url);
				if (!still || (!image && fetched.title.isEmpty())) {
					if (image) {
						QFile::remove(image->path);
					}
					if (still) {
						clearLinkPreview();
					}
					return;
				}
				_linkPreview->loading = false;
				_linkPreview->data = {
					.url = fetched.url,
					.title = fetched.title,
					.description = fetched.description,
					.date = fetched.date,
					.image = image,
				};
				_linkPreview->thumbnail = thumbnail;
				_previewBar->update();
			});
		});
	}, lifetime());
}

// Mirrors Signal-Desktop's maybeGrabLinkPreview: the first link that can
// have a preview, keeping the one shown while it's still in the text.
void Widget::checkLinkPreview() {
	const auto text = _field->getLastText();
	if (text.isEmpty()) {
		_linkPreviewExcluded.clear();
	}
	if (!Core::LinkPreviewsSetting()
		|| !_session->service()->phoneSettings().linkPreviews
		|| _id.isEmpty()) {
		clearLinkPreview();
		return;
	}
	if (_linkPreview && ranges::contains(FindLinks(text), _linkPreview->url)) {
		return;
	}
	const auto links = FindLinks(text, _field->textCursor().position());
	const auto i = ranges::find_if(links, [&](const QString &link) {
		return link.startsWith(u"https://"_q, Qt::CaseInsensitive)
			&& !_linkPreviewExcluded.contains(link);
	});
	if (i == end(links)) {
		clearLinkPreview();
		return;
	}
	if (_linkPreview) {
		clearLinkPreview();
	}
	const auto url = *i;
	_linkPreview = LinkPreview{ .url = url };
	refreshEditBar();
	if (!Calls::Instance::IsCallLinkUrl(url)) {
		_session->service()->fetchLinkPreview(url);
		return;
	}
	// A call link shows its name, as Signal-Desktop's getCallLinkPreview.
	_session->callLinkName(url, crl::guard(this, [=](
			std::optional<QString> name) {
		if (!_linkPreview
			|| !_linkPreview->loading
			|| (_linkPreview->url != url)) {
			return;
		} else if (!name) {
			_linkPreviewExcluded.emplace(url);
			clearLinkPreview();
			return;
		}
		_linkPreview->loading = false;
		_linkPreview->data = {
			.url = url,
			.title = name->isEmpty() ? u"Signal Call"_q : *name,
			.description = u"Use this link to join a Signal call"_q,
		};
		_previewBar->update();
	}));
}

auto Widget::takeLinkPreview(const Data::FormattedText &text)
-> std::optional<Data::OutgoingLinkPreview> {
	const auto staged = std::exchange(_linkPreview, std::nullopt);
	const auto preview = (staged
		&& !staged->loading
		&& text.body.contains(staged->url))
		? std::make_optional(staged->data)
		: std::nullopt;
	// The core takes the picture of the one it's sent.
	if (staged && !preview && staged->data.image) {
		QFile::remove(staged->data.image->path);
	}
	refreshEditBar();
	return preview;
}

void Widget::clearLinkPreview() {
	if (!_linkPreview) {
		return;
	}
	if (const auto &image = _linkPreview->data.image) {
		QFile::remove(image->path);
	}
	_linkPreview = std::nullopt;
	refreshEditBar();
}

void Widget::startEditing(const Data::Message &message) {
	if (!canSend()) {
		return;
	}
	clearLinkPreview();
	_linkPreviewExcluded.clear();
	_replyTo = std::nullopt;
	_editing = message;
	updateSendType();
	const auto text = Data::ComposeText(_session, Data::MessageText(message));
	_field->setTextWithTags(text);
	_field->setCursorPosition(text.text.size());
	_field->setFocus();
	// The message's preview stays unless its link goes, like in
	// Signal-Desktop's editing.
	if (const auto &preview = message.linkPreview) {
		const auto &image = preview->image;
		const auto ready = image
			&& (image->state == Data::AttachmentState::Ready)
			&& !image->path.isEmpty();
		_linkPreview = LinkPreview{
			.url = preview->url,
			.loading = false,
			.data = {
				.url = preview->url,
				.title = preview->title,
				.description = preview->description,
				.date = preview->date,
				.existing = true,
			},
			.thumbnail = ready ? PrepareThumbnail(image->path) : QImage(),
		};
	}
	refreshEditBar();
}

void Widget::cancelEditing() {
	if (!_editing) {
		return;
	}
	_editing = std::nullopt;
	clearLinkPreview();
	_field->clear();
	updateSendType();
	refreshEditBar();
}

void Widget::startReplying(const Data::Message &message) {
	if (!canSend()) {
		return;
	}
	cancelEditing();
	_replyTo = message;
	_field->setFocus();
	refreshEditBar();
}

void Widget::cancelReplying() {
	if (!_replyTo) {
		return;
	}
	_replyTo = std::nullopt;
	refreshEditBar();
}

void Widget::chooseForwardTarget(const Data::Message &message) {
	const auto session = _session;
	if (session->service()->unlinked()) {
		_showBox(Box(Intro::RelinkBox, session->service()));
		return;
	}
	const auto id = message.id;
	const auto weak = QPointer<QWidget>(this);
	_showBox(Box(ForwardBox, session, [=](const QString &conversationId) {
		session->service()->forwardMessages({ id }, { conversationId });
		if (const auto strong = weak.data()) {
			Ui::Toast::Show(
				strong->window(),
				u"Forwarded to %1"_q.arg(session->name(conversationId)));
		}
	}));
}

void Widget::confirmDelete(const Data::Message &message) {
	using Status = Data::MessageStatus;
	const auto never = message.outgoing
		&& (message.status == Status::Failed
			|| message.status == Status::Sending);
	const auto age = QDateTime::currentMSecsSinceEpoch()
		- int64(message.sentAt);
	const auto conversation = _session->conversation(_id);
	// Calls are deleted from the call history on our devices only.
	const auto ours = message.outgoing
		&& (!conversation || conversation->reachable())
		&& !never
		&& !message.deleted
		&& !message.call
		&& !_session->isSelf(_id)
		&& (age <= kDeleteForEveryoneMaxAge);
	// Signal-Desktop's canSendDeleteForEveryone: a group's admins delete
	// anyone's message, within a day.
	const auto admin = !message.outgoing
		&& !message.deleted
		&& !message.call
		&& conversation
		&& conversation->group
		&& conversation->admin
		&& (age <= kDeleteForEveryoneMaxAge);
	const auto everyone = ours || admin;
	const auto everyoneLabel = (!conversation || conversation->group)
		? u"Delete for everyone"_q
		: u"Also delete for %1"_q.arg(conversation->title);
	const auto text = never
		? u"This message wasn't sent, so it will just disappear."_q
		: message.call
		? u"Are you sure you want to delete this call from the history?"_q
		: admin
		? (u"Are you sure you want to delete this message? Deleted for "_q
			+ u"everyone, group members will see that you deleted it as "_q
			+ u"an admin."_q)
		: u"Are you sure you want to delete this message?"_q;
	const auto service = _session->service();
	const auto id = message.id;
	_showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->setTitle(rpl::single(u"Delete message"_q));
		box->addRow(object_ptr<Ui::FlatLabel>(box, text, st::boxLabel));
		const auto checkbox = everyone
			? box->addRow(
				object_ptr<Ui::Checkbox>(
					box,
					everyoneLabel,
					true,
					st::defaultBoxCheckbox),
				st::historyDeleteCheckboxPadding)
			: nullptr;
		box->addButton(rpl::single(u"Delete"_q), [=] {
			if (_editing && _editing->id == id) {
				cancelEditing();
			}
			if (_replyTo && _replyTo->id == id) {
				cancelReplying();
			}
			service->deleteMessages({ id }, checkbox && checkbox->checked());
			box->closeBox();
		}, st::attentionBoxButton);
		box->addButton(rpl::single(u"Cancel"_q), [=] {
			box->closeBox();
		});
	}));
}

void Widget::setupPinnedBar() {
	_pinnedBar->hide();
	_pinnedBar->jumpRequests(
	) | rpl::on_next([=](int64 messageId) {
		showMessage(messageId);
	}, _pinnedBar->lifetime());
	_pinnedBar->unpinRequests(
	) | rpl::on_next([=](const Data::Message &message) {
		confirmUnpin(message);
	}, _pinnedBar->lifetime());
	_session->service()->pinnedMessages(
	) | rpl::filter([=](const Data::PinnedMessages &pinned) {
		return (pinned.conversationId == _id);
	}) | rpl::on_next([=](Data::PinnedMessages pinned) {
		applyPins(std::move(pinned.pins));
	}, lifetime());
}

void Widget::applyPins(std::vector<Data::PinnedMessage> pins) {
	_pinnedIds.clear();
	for (const auto &pin : pins) {
		_pinnedIds.emplace(pin.message.id);
	}
	if (_list) {
		_list->setPinned(_pinnedIds);
	}
	const auto shown = !pins.empty() && !_id.isEmpty();
	_pinnedBar->setPins(std::move(pins));
	_pinnedBar->setCanUnpin(canPin());
	if (_pinnedBar->isHidden() == shown) {
		_pinnedBar->setVisible(shown);
		updateGeometry();
	}
}

bool Widget::canPin() const {
	const auto conversation = _session->conversation(_id);
	return conversation
		&& conversation->reachable()
		&& (!conversation->group || conversation->canEdit);
}

void Widget::choosePinDuration(const Data::Message &message) {
	const auto service = _session->service();
	const auto id = message.id;
	const auto full = int(_pinnedIds.size()) >= kMaxPinnedMessages;
	_showBox(Box(PinMessageBox, full, [=](int seconds) {
		service->pinMessage(id, seconds);
	}));
}

void Widget::confirmUnpin(const Data::Message &message) {
	const auto service = _session->service();
	const auto id = message.id;
	const auto group = _session->conversation(_id)
		&& _session->conversation(_id)->group;
	_showBox(Box([=](not_null<Ui::GenericBox*> box) {
		box->setTitle(rpl::single(u"Unpin message"_q));
		box->addRow(
			object_ptr<Ui::FlatLabel>(
				box,
				(group
					? u"It will be unpinned for the members of this group."_q
					: u"It will be unpinned for both of you."_q),
				st::boxLabel));
		box->addButton(rpl::single(u"Unpin"_q), [=] {
			service->unpinMessage(id);
			box->closeBox();
		});
		box->addButton(rpl::single(u"Cancel"_q), [=] {
			box->closeBox();
		});
	}));
}

void Widget::showTimerMenu() {
	const auto conversation = _session->conversation(_id);
	if (!conversation) {
		return;
	} else if (conversation->group && !conversation->canEdit) {
		Ui::Toast::Show(
			window(),
			u"Only admins can change the timer of this group."_q);
		return;
	}
	_menu = base::make_unique_q<Ui::PopupMenu>(this);
	const auto service = _session->service();
	const auto id = _id;
	Ui::FillTimerMenu(_menu.get(), conversation->expireTimer, [=](int seconds) {
		service->setTimer(id, seconds);
	});
	_menu->popup(QCursor::pos());
}

void Widget::showAttachMenu() {
	if (!canSend() || _id.isEmpty()) {
		return;
	}
	_menu = base::make_unique_q<Ui::PopupMenu>(this, st::historyChatMenu);
	_attach->setForceRippled(true);
	_menu->setDestroyedCallback(crl::guard(this, [=] {
		_attach->setForceRippled(false);
	}));
	_menu->addAction(u"Photo or video"_q, [=] {
		chooseFiles(MediaFilter());
	}, &st::historyMenuIconPhoto);
	_menu->addAction(u"Document"_q, [=] {
		chooseFiles();
	}, &st::historyMenuIconFile);
	_menu->addAction(u"Music"_q, [=] {
		chooseFiles(MusicFilter());
	}, &st::historyMenuIconMusic);
	// Signal-Desktop sends polls in groups; in 1:1 chats only behind a
	// remote flag.
	const auto conversation = _session->conversation(_id);
	if (conversation && conversation->group) {
		const auto id = _id;
		const auto session = _session;
		const auto showBox = _showBox;
		_menu->addAction(u"Poll"_q, [=] {
			showBox(Box(PollCreateBox, session, id));
		}, &st::historyMenuIconPoll);
	}
	_menu->setForcedOrigin(Ui::PanelAnimation::Origin::BottomLeft);
	const auto &position = st::historyAttachMenuPosition;
	_menu->popup(_attach->mapToGlobal(QPoint(
		position.x() - Ui::BoxShadow::ExtendFor(_menu->st().shadow).left(),
		position.y())));
}

void Widget::updateSendType() {
	const auto empty = _field->getLastText().trimmed().isEmpty();
	_send->setType((_editing || !empty)
		? SendButton::Type::Send
		: SendButton::Type::Record);
}

void Widget::startRecording(QPoint pressPosition) {
	if (!canSend() || _id.isEmpty() || _recordBar) {
		return;
	}
	_emojiPanel->hideAnimated();
	_session->audio().pause();
	auto bar = base::make_unique_q<VoiceRecordBar>(this, _composer, _send);
	if (!bar->start(pressPosition)) {
		Ui::Toast::Show(
			window(),
			u"Could not start audio recording. "
				"Please check your microphone."_q);
		return;
	}
	_recordBar = std::move(bar);
	const auto raw = _recordBar.get();
	const auto close = [=] {
		crl::on_main(this, [=] {
			if (_recordBar.get() == raw) {
				_recordBar = nullptr;
			}
		});
	};
	raw->recorded(
	) | rpl::on_next([=](Media::VoiceRecording recording) {
		sendVoice(std::move(recording));
		close();
	}, raw->lifetime());
	raw->cancelled(
	) | rpl::on_next(close, raw->lifetime());
}

void Widget::sendVoice(Media::VoiceRecording recording) {
	if (!canSend() || _id.isEmpty()) {
		return;
	} else if (confirmSafety([=] { sendVoice(recording); })) {
		return;
	}
	const auto id = _id;
	const auto quote = replyQuote();
	cancelReplying();

	const auto service = _session->service();
	const auto rate = recording.sampleRate;
	crl::async([=, samples = std::move(recording.samples)] {
		QDir().mkpath(Media::TemporaryDir());
		const auto path = Media::TemporaryDir()
			+ QUuid::createUuid().toString(QUuid::WithoutBraces)
			+ u".pcm"_q;
		auto file = QFile(path);
		if (!file.open(QIODevice::WriteOnly)
			|| file.write(samples) != samples.size()) {
			return;
		}
		file.close();
		crl::on_main(service, [=] {
			service->sendVoice(id, path, rate, quote);
		});
	});
}

// Signal's apps send a picture of what a reply quotes, its first
// attachment.
Data::OutgoingQuote Widget::replyQuote() const {
	if (!_replyTo) {
		return {};
	}
	auto result = Data::OutgoingQuote{ .id = _replyTo->id };
	if (!_replyTo->attachments.empty() && !_replyTo->viewOnce) {
		result.thumbnail = Media::PrepareQuoteThumbnail(
			_replyTo->attachments.front());
	}
	return result;
}

void Widget::setSearchAvailable(bool available) {
	_searchButton->setVisible(available);
	updateGeometry();
}

void Widget::showReactionPicker(int64 messageId, QPoint globalPosition) {
	using EmojiPanel = ChatHelpers::EmojiPanel;
	_reactionPanel = base::make_unique_q<EmojiPanel>(
		this,
		EmojiPanel::Mode::Popup);
	const auto panel = _reactionPanel.get();
	panel->chosen(
	) | rpl::on_next([=](EmojiPtr emoji) {
		if (_list) {
			_list->react(messageId, emoji->text());
		}
	}, panel->lifetime());
	panel->moveNear(mapFromGlobal(globalPosition));
	panel->showAnimated();
}

void Widget::chooseFiles(const QString &filter) {
	if (!canSend() || _id.isEmpty()) {
		return;
	}
	const auto paths = QFileDialog::getOpenFileNames(
		window(),
		u"Choose Files"_q,
		QString(),
		filter);
	if (!paths.isEmpty()) {
		sendFiles([=] { return Media::DescribeFiles(paths); });
	}
}

bool Widget::sendMimeData(not_null<const QMimeData*> data) {
	if (auto read = Media::FilesFromMimeData(data)) {
		sendFiles(std::move(read));
		return true;
	}
	return false;
}

// Reading files and saving a pasted picture take a moment, so they run
// off the UI thread; then the box confirms them.
void Widget::sendFiles(Fn<std::vector<Data::OutgoingFile>()> read) {
	if (!canSend() || _id.isEmpty()) {
		return;
	}
	const auto id = _id;
	const auto weak = base::make_weak(this);
	crl::async([=] {
		auto files = read();
		crl::on_main(weak, [=, files = std::move(files)]() mutable {
			if (files.empty() || id != _id) {
				return;
			} else if (ranges::all_of(
					files,
					Media::IsDangerous,
					&Data::OutgoingFile::fileName)) {
				Ui::Toast::Show(window(), Media::DangerousText());
				return;
			}
			_showBox(Box(SendFilesBox, SendFilesDescriptor{
				.files = std::move(files),
				.caption = _field->getTextWithTags(),
				.canViewOnce = !_replyTo.has_value(),
				.keepCaption = [=](const TextWithTags &text) {
					if (weak && id == _id) {
						_field->setTextWithTags(text);
						_field->setCursorPosition(text.text.size());
					}
				},
				.send = [=](SendFilesOptions options) {
					if (weak) {
						sendChosenFiles(id, std::move(options));
					}
				},
			}));
		});
	});
}

// Photos are re-encoded at the quality chosen, off the UI thread too.
void Widget::sendChosenFiles(const QString &id, SendFilesOptions options) {
	const auto files = std::move(options.files);
	const auto highQuality = options.highQuality;
	const auto viewOnce = options.viewOnce;
	crl::async([=, weak = base::make_weak(this)] {
		auto prepared = Media::PrepareFiles(files, highQuality);
		crl::on_main(weak, [=, prepared = std::move(prepared)] {
			sendPreparedFiles(id, prepared, viewOnce);
		});
	});
}

void Widget::sendPreparedFiles(
		const QString &id,
		std::vector<Data::OutgoingFile> files,
		bool viewOnce) {
	// Signal-Desktop's composer drops the text of view-once media; here it
	// stays in the composer.
	const auto caption = viewOnce ? Data::FormattedText() : composedText();
	if (id != _id || !canSend() || files.empty() || tooLong(caption)) {
		return;
	} else if (confirmSafety([=] { sendPreparedFiles(id, files, viewOnce); })) {
		return;
	}
	cancelEditing();
	_session->typing().sent(id);
	const auto quote = replyQuote();
	cancelReplying();
	if (!viewOnce) {
		_field->clear();
	}
	_session->service()->sendFiles(id, caption, files, quote, viewOnce);
}

void Widget::showMedia(Data::MediaGallery gallery) {
	if (!gallery.items.empty()) {
		Ui::CreateChild<Media::Viewer>(window(), _session, std::move(gallery));
	}
}

// Like Signal-Desktop's showLightboxForViewOnceMedia, the file is read
// first, then erased as it shows.
void Widget::openViewOnce(const Data::Message &message) {
	if (message.attachments.empty()) {
		return;
	}
	const auto attachment = message.attachments.front();
	const auto id = message.id;
	const auto service = _session->service();
	const auto weak = QPointer<QWidget>(this);
	crl::async([=] {
		auto data = Media::ReadFile(attachment.path);
		crl::on_main(service, [=, data = std::move(data)]() mutable {
			if (!weak || data.isEmpty()) {
				return;
			}
			service->openViewOnce(id);
			Ui::CreateChild<Media::Viewer>(
				window(),
				_session,
				Data::MediaGallery{ .items = { attachment } },
				std::move(data));
		});
	});
}

void Widget::dragEnterEvent(QDragEnterEvent *e) {
	const auto files = !_id.isEmpty()
		&& canSend()
		&& ranges::any_of(e->mimeData()->urls(), &QUrl::isLocalFile);
	if (files) {
		e->acceptProposedAction();
	}
}

void Widget::dragMoveEvent(QDragMoveEvent *e) {
	e->acceptProposedAction();
}

void Widget::dropEvent(QDropEvent *e) {
	if (sendMimeData(e->mimeData())) {
		e->acceptProposedAction();
	}
}

void Widget::showMessage(int64 messageId) {
	if (_list) {
		_list->jumpTo(messageId);
	}
}

const QString &Widget::conversationId() const {
	return _id;
}

rpl::producer<> Widget::infoToggleRequests() const {
	return _infoToggleRequests.events();
}

rpl::producer<> Widget::closeRequests() const {
	return _closeRequests.events();
}

rpl::producer<bool> Widget::callRequests() const {
	return _callRequests.events();
}

void Widget::setGroupCall(int participants) {
	_groupCallStatus->setText((participants == 1)
		? u"1 participant"_q
		: u"%1 participants"_q.arg(participants));
	_groupCallBar->setVisible(participants > 0 && !_id.isEmpty());
	updateGeometry();
}

rpl::producer<> Widget::searchRequests() const {
	return _searchRequests.events();
}

void Widget::setSearchInChat(const QString &id) {
	_searchInChat = id;
	_searchButton->setForceRippled(!_id.isEmpty() && _searchInChat == _id);
}

rpl::producer<QString> Widget::profileRequests() const {
	return _profileRequests.events();
}

rpl::producer<QString> Widget::chatRequests() const {
	return _chatRequests.events();
}

void Widget::setInfoShown(bool shown) {
	_infoToggle->setIconOverride(
		shown ? &st::historyTopBarInfoActive : nullptr,
		shown ? &st::historyTopBarInfoActive : nullptr);
}

void Widget::showConversation(const QString &id) {
	cancelEditing();
	cancelReplying();
	clearLinkPreview();
	_linkPreviewExcluded.clear();
	hideChooseTheme();
	_emojiPanel->hideFast();
	_reactionPanel = nullptr;
	_recordBar = nullptr;
	_id = id;
	_mentions->setMembers({});
	_mentionMembers = -1;
	if (const auto conversation = _session->conversation(_id)) {
		if (conversation->group) {
			_session->service()->loadInfo(_id);
		}
	}
	setSearchInChat(_searchInChat);
	const auto shown = !_id.isEmpty();
	_topBar->setVisible(shown);
	_scroll->setVisible(shown);
	_composer->setVisible(shown);
	_list = nullptr;
	applyPins({});
	if (shown) {
		_session->service()->loadPinnedMessages(_id);
	}
	refreshEmptyText();
	if (!shown) {
		_scroll->setOwnedWidget(object_ptr<Ui::RpWidget>(_scroll.get()));
		refreshTheme();
		update();
		return;
	}

	createList();
	updateTitle();
	updateGeometry();
	// What we read here counts right away.
	_readTimer.cancel();
	// A chat that was marked unread is read as it opens, like in
	// Signal-Desktop's onConversationOpened; its messages when they show.
	const auto conversation = _session->conversation(_id);
	if (conversation && conversation->markedUnread) {
		_session->service()->markRead(_id, 0);
	}
	askAboutHeldUp();
	_field->clear();
	_field->setFocus();
	update();
}

void Widget::createList() {
	// The area still scrolls as it lets the old one go.
	_list = nullptr;
	_list = _scroll->setOwnedWidget(object_ptr<ListWidget>(
		_scroll.get(),
		_session,
		_id)).data();
	_list->setPinned(_pinnedIds);
	_list->pinRequests(
	) | rpl::on_next([=](const Data::Message &message) {
		choosePinDuration(message);
	}, _list->lifetime());
	_list->unpinRequests(
	) | rpl::on_next([=](const Data::Message &message) {
		_session->service()->unpinMessage(message.id);
	}, _list->lifetime());
	_list->scrollRequests(
	) | rpl::on_next([=](int top) {
		_scroll->scrollToY(top);
	}, _list->lifetime());
	_list->viewChanges(
	) | rpl::on_next([=] {
		checkSeen();
		updateJumpDown();
	}, _list->lifetime());
	// After the list laid out what the events brought.
	_session->service()->eventsHandled(
	) | rpl::on_next([=] {
		checkSeen();
		updateJumpDown();
		refreshEmptyText();
	}, _list->lifetime());
	_list->mediaOpenRequests(
	) | rpl::on_next([=](Data::MediaGallery gallery) {
		showMedia(std::move(gallery));
	}, _list->lifetime());
	_list->editRequests(
	) | rpl::on_next([=](const Data::Message &message) {
		startEditing(message);
	}, _list->lifetime());
	_list->replyRequests(
	) | rpl::on_next([=](const Data::Message &message) {
		startReplying(message);
	}, _list->lifetime());
	_list->profileRequests(
	) | rpl::start_to_stream(_profileRequests, _list->lifetime());
	_list->callRequests(
	) | rpl::start_to_stream(_callRequests, _list->lifetime());
	_list->forwardRequests(
	) | rpl::on_next([=](const Data::Message &message) {
		chooseForwardTarget(message);
	}, _list->lifetime());
	_list->pollVotesRequests(
	) | rpl::on_next([=](const Data::Message &message) {
		_showBox(Box(PollVotesBox, _session, message));
	}, _list->lifetime());
	_list->editHistoryRequests(
	) | rpl::on_next([=](const Data::Message &message) {
		_showBox(Box(EditHistoryBox, _session, message));
	}, _list->lifetime());
	// Like Signal-Desktop, the chat with someone shared is made as it's
	// opened.
	const auto messageContact = [=](const Data::Message &message) {
		if (message.contact && !message.contact->chat.isEmpty()) {
			_session->service()->messageSharedContact(message.id);
			_chatRequests.fire_copy(message.contact->chat);
		}
	};
	_list->contactRequests(
	) | rpl::on_next([=](const Data::Message &message) {
		if (const auto &contact = message.contact) {
			_showBox(Box(ContactBox, *contact, [=] {
				messageContact(message);
			}));
		}
	}, _list->lifetime());
	_list->contactChatRequests(
	) | rpl::on_next(messageContact, _list->lifetime());
	_list->viewOnceRequests(
	) | rpl::on_next([=](const Data::Message &message) {
		openViewOnce(message);
	}, _list->lifetime());
	_list->reactionPickerRequests(
	) | rpl::on_next([=](const ListWidget::ReactionPickerRequest &request) {
		showReactionPicker(request.messageId, request.globalPosition);
	}, _list->lifetime());
	_list->deleteRequests(
	) | rpl::on_next([=](const Data::Message &message) {
		confirmDelete(message);
	}, _list->lifetime());
	_jumpDownAnimation.stop();
	_jumpDownShown = false;
	moveJumpDown();
	refreshTheme();
	applyBlur();
}

void Widget::updateStatus() {
	const auto conversation = _session->conversation(_id);
	const auto typing = _session->typingText(_id);
	_status->setText(!typing.isEmpty()
		? typing
		: conversation
		? Status(*conversation)
		: QString());
	_status->setTextColorOverride(typing.isEmpty()
		? std::optional<QColor>()
		: st::windowActiveTextFg->c);
	_typingDots->setVisible(!typing.isEmpty());
	if (typing.isEmpty()) {
		_typingAnimation.stop();
	} else if (!_typingAnimation.animating()) {
		_typingAnimation.start();
	}
}

void Widget::updateTitle() {
	const auto conversation = _session->conversation(_id);
	_title->setText(conversation ? conversation->title : QString());
	updateStatus();
	const auto sending = canSend();
	const auto unlinked = _session->service()->unlinked();
	const auto timer = conversation ? conversation->expireTimer : 0;
	_unblock->setVisible(conversation && conversation->blocked && !unlinked);
	_relink->setVisible(conversation
		&& unlinked
		&& ReadOnlyText(*conversation).isEmpty());
	updateRequest();
	_callButton->setVisible(conversation
		&& !unlinked
		&& !conversation->blocked
		&& !conversation->left
		&& conversation->accepted
		&& !_session->isSelf(_id));
	const auto group = conversation && conversation->group;
	_callButton->setIconOverride(
		group ? &st::historyTopBarGroupCallIcon : nullptr,
		group ? &st::historyTopBarGroupCallIconOver : nullptr);
	_field->setVisible(sending);
	_send->setVisible(sending);
	_attach->setVisible(sending);
	_emoji->setVisible(sending);
	if (!sending) {
		_emojiPanel->hideFast();
	}
	_timer->setVisible(sending && timer > 0);
	_timer->setText(timer ? Ui::FormatDurationShort(timer) : QString());
	_composer->update();
	updateGeometry();
}

bool Widget::confirmSafety(Fn<void()> send) {
	const auto conversation = _session->conversation(_id);
	if (!conversation) {
		return false;
	}
	const auto untrusted = conversation->untrusted;
	const auto approved = ranges::all_of(untrusted, [&](const QString &id) {
		return ranges::contains(_approvedSafety, id);
	});
	if (approved) {
		return false;
	}
	auto box = Box(Info::SafetyChangedBox, _session, _id, [=] {
		_approvedSafety.insert(
			end(_approvedSafety),
			begin(untrusted),
			end(untrusted));
		send();
	}, _showBox);
	_safetyBox = box.data();
	_showBox(std::move(box));
	return true;
}

// Something we wrote here waits because a safety number changed, which
// may have shown only as it was sent.
void Widget::askAboutHeldUp() {
	const auto conversation = _session->conversation(_id);
	if (conversation
		&& conversation->heldUp
		&& !_safetyBox
		&& isVisible()
		&& window()->isActiveWindow()) {
		[[maybe_unused]] const auto asked = confirmSafety([] {});
	}
}

bool Widget::canSend() const {
	const auto conversation = _session->conversation(_id);
	return !_session->service()->unlinked()
		&& (!conversation || conversation->canWrite());
}

void Widget::updateRequest() {
	const auto conversation = _session->conversation(_id);
	const auto requesting = conversation && conversation->requesting;
	const auto request = conversation
		&& !conversation->blocked
		&& !_session->service()->unlinked()
		&& (requesting
			|| conversation->invited
			|| (!conversation->accepted && !conversation->left));
	_request->setVisible(request);
	if (!request) {
		return;
	}
	// While an admin decides, the request can only be taken back.
	_requestBlock->setVisible(!requesting);
	_requestAccept->setVisible(!requesting);
	_requestDelete->setText(requesting ? u"Cancel Request"_q : u"Delete"_q);
	// Signal-Desktop's MessageRequestActions and GroupV2PendingApprovalActions.
	_requestText->setMarkedText(requesting
		? TextWithEntities{ u"Your request to join has been sent to the "
			"group admin. You'll be notified when they take action."_q }
		: conversation->group
		? TextWithEntities{ u"Join this group and share your name and photo "
			"with its members? They won't know you've seen their messages "
			"until you accept."_q }
		: TextWithEntities{ u"Let "_q }.append(
			Ui::Text::Bold(conversation->title)
		).append(u" message you and share your name and photo with them? "
			"They won't know you've seen their messages until you "
			"accept."_q));
}

void Widget::layoutRequest(int width) {
	if (_request->isHidden()) {
		return;
	}
	const auto &padding = st::historyRequestPadding;
	_requestText->resizeToWidth(
		std::max(width - padding.left() - padding.right(), 1));
	_requestText->moveToLeft(padding.left(), padding.top());
	const auto buttonsTop = padding.top()
		+ _requestText->height()
		+ padding.bottom();
	auto buttons = std::vector<not_null<Ui::FlatButton*>>();
	for (const auto button : { _requestBlock, _requestDelete, _requestAccept }) {
		if (!button->isHidden()) {
			buttons.push_back(button);
		}
	}
	// Clear of the card's round corners.
	const auto radius = st::historyComposeDockRadius;
	const auto inner = std::max(width - 2 * radius, 1);
	const auto count = int(buttons.size());
	for (auto i = 0; i != count; ++i) {
		const auto left = radius + inner * i / count;
		const auto right = radius + inner * (i + 1) / count;
		buttons[i]->setGeometry(
			left,
			buttonsTop,
			right - left,
			st::historyUnblock.height);
	}
	_request->resize(width, buttonsTop + st::historyUnblock.height);
}

void Widget::checkSeen() {
	if (!_readTimer.isActive()) {
		readSeen();
		_readTimer.callOnce(kReadInterval);
	}
}

void Widget::readSeen() {
	if (!_list || !isVisible() || !window()->isActiveWindow()) {
		return;
	}
	const auto till = _list->readSeen();
	const auto conversation = _session->conversation(_id);
	if (till && conversation && HasUnread(*conversation)) {
		_session->service()->markRead(_id, till);
	}
}

void Widget::setupJumpDown() {
	_jumpDown->setClickedCallback([=] {
		if (_list) {
			_list->jumpDown();
		}
	});
	base::install_event_filter(_jumpDown, [=](not_null<QEvent*> e) {
		return (e->type() == QEvent::Wheel && _scroll->viewportEvent(e))
			? base::EventFilterResult::Cancel
			: base::EventFilterResult::Continue;
	});
}

void Widget::updateJumpDown() {
	const auto shown = _list && _list->canJumpDown();
	const auto conversation = _session->conversation(_id);
	if (shown && conversation) {
		_jumpDown->setUnreadCount(conversation->unread);
	}
	if (_jumpDownShown != shown) {
		_jumpDownShown = shown;
		_jumpDownAnimation.start(
			[=] { moveJumpDown(); },
			shown ? 0. : 1.,
			shown ? 1. : 0.,
			kJumpDownDuration);
		moveJumpDown();
	}
}

// Comes up from behind the composer's card, on its right side.
void Widget::moveJumpDown() {
	const auto shown = _jumpDownAnimation.value(_jumpDownShown ? 1. : 0.);
	_jumpDown->setVisible(shown > 0.);
	const auto card = _jumpDown->card();
	const auto bottom = _scroll->height();
	_jumpDown->move(
		(_scroll->width()
			- st::historyComposeDockMargins.right()
			- card.width()
			- card.x()),
		anim::interpolate(
			bottom,
			(bottom
				- st::historyToDownSkip
				- card.height()
				- card.y()),
			shown));
}

Data::FormattedText Widget::composedText() const {
	return Data::ParseComposed(_field->getTextWithAppliedMarkdown());
}

bool Widget::tooLong(const Data::FormattedText &text) {
	if (text.body.toUtf8().size() <= kMaxTextBytes) {
		return false;
	}
	Ui::Toast::Show(window(), u"Message body is too long."_q);
	return true;
}

void Widget::send() {
	const auto text = composedText();
	if (tooLong(text)) {
		return;
	} else if (_editing) {
		const auto editing = *_editing;
		_session->typing().sent(_id);
		auto preview = takeLinkPreview(text);
		cancelEditing();
		const auto previewChanged = preview
			? !preview->existing
			: editing.linkPreview.has_value();
		if (!text.body.isEmpty()
			&& (text != Data::MessageText(editing) || previewChanged)) {
			_session->service()->editMessage(editing.id, text, preview);
		} else if (preview && preview->image) {
			QFile::remove(preview->image->path);
		}
		return;
	}
	if (_id.isEmpty() || text.body.isEmpty() || !canSend()) {
		return;
	} else if (confirmSafety([=] { send(); })) {
		return;
	}
	const auto quote = replyQuote();
	cancelReplying();
	const auto preview = takeLinkPreview(text);
	_session->service()->sendText(_id, text, quote, preview);
	_session->typing().sent(_id);
	_field->clear();
}

int Widget::composerHeight() const {
	if (!_request->isHidden()) {
		// Above the card's outline.
		return _request->height() + st::lineWidth;
	}
	return std::max(
		2 * FieldVerticalSkip() + _field->height(),
		st::historySend.height);
}

void Widget::updateGeometry() {
	// The header goes from side to side, over the info card's column too,
	// with a shadow under it; the bars under it float on cards over the
	// top of the messages, clear of the info card.
	const auto contentWidth = std::max(width() - _leftInset - _rightInset, 1);
	const auto &topDock = st::historyTopDockMargins;
	const auto topLeft = _leftInset + topDock.left();
	const auto topWidth = std::max(
		contentWidth - topDock.left() - topDock.right(),
		1);
	const auto barHeight = st::historyTopBarHeight;
	const auto padding = st::historyTopBarPadding
		+ QMargins(_titleControlsLeft, 0, 0, 0);
	const auto barWidth = width();
	_topBar->setGeometry(0, 0, barWidth, barHeight);
	_topBarShadow->setGeometry(
		0,
		barHeight,
		barWidth,
		Window::Theme::EdgeShadowExtent(Window::Theme::EdgeShadowSide::Bottom));
	_topBarShadow->setVisible(!_topBar->isHidden());
	const auto buttons = _titleControlsRight;
	_menuToggle->moveToRight(buttons, 0);
	_infoToggle->moveToRight(buttons + _menuToggle->width(), 0);
	_searchButton->moveToRight(
		buttons + _menuToggle->width() + _infoToggle->width(),
		0);
	_callButton->moveToRight(
		buttons
			+ _menuToggle->width()
			+ _infoToggle->width()
			+ (_searchButton->isHidden() ? 0 : _searchButton->width()),
		0);
	const auto titleRight = buttons
		+ _menuToggle->width()
		+ _infoToggle->width()
		+ (_searchButton->isHidden() ? 0 : _searchButton->width())
		+ (_callButton->isHidden() ? 0 : _callButton->width());
	_title->resizeToWidth(std::max(
		std::min(
			_title->textMaxWidth(),
			barWidth - padding.left() - titleRight),
		1));
	const auto hasStatus = (_status->textMaxWidth() > 0);
	_title->moveToLeft(
		padding.left(),
		hasStatus
			? st::historyTopBarTitleTop
			: (barHeight - _title->height()) / 2);
	const auto dots = _typingDots->isHidden() ? 0 : _typingDots->width();
	_status->setVisible(hasStatus);
	_status->resizeToWidth(std::max(
		std::min(
			_status->textMaxWidth(),
			barWidth - padding.left() - dots - titleRight),
		1));
	_status->moveToLeft(padding.left() + dots, st::historyTopBarStatusTop);
	_typingDots->moveToLeft(padding.left(), st::historyTopBarStatusTop);
	_titleButton->setGeometry(
		padding.left(),
		0,
		std::max(
			_title->width(),
			hasStatus ? (dots + _status->width()) : 0),
		barHeight);

	// The composer and the bars over it on their floating card.
	const auto &dock = st::historyComposeDockMargins;
	const auto radius = st::historyComposeDockRadius;
	const auto cardLeft = _leftInset + dock.left();
	const auto cardWidth = std::max(
		contentWidth - dock.left() - dock.right(),
		1);
	const auto cardBottom = height() - dock.bottom();
	const auto timer = _timer->isHidden() ? 0 : _timer->width();
	const auto emoji = _emoji->isHidden() ? 0 : _emoji->width();
	_field->resizeToWidth(std::max(
		cardWidth
			- _attach->width()
			- st::historyComposeFieldSkip
			- timer
			- emoji
			- _send->width(),
		1));
	layoutRequest(cardWidth);
	const auto composer = composerHeight();
	_composer->setGeometry(cardLeft, cardBottom - composer, cardWidth, composer);
	// Buttons filling it stay clear of the round corners and the outline.
	const auto line = st::lineWidth;
	for (const auto button : { _unblock, _relink }) {
		button->setGeometry(
			radius,
			line,
			cardWidth - 2 * radius,
			composer - 2 * line);
	}
	_request->moveToLeft(0, 0);
	_attach->moveToLeft(0, composer - _attach->height());
	_field->moveToLeft(_attach->width(), FieldVerticalSkip());
	_send->moveToRight(0, composer - _send->height());
	_emoji->moveToRight(_send->width(), composer - _emoji->height());
	_timer->moveToRight(
		_send->width() + emoji,
		composer - _timer->height());
	if (_emojiPanel) {
		_emojiPanel->moveBottomRight(
			cardBottom - _send->height(),
			cardLeft + cardWidth);
	}
	if (_recordBar) {
		_recordBar->updateGeometry();
	}

	const auto edit = (_editing || _replyTo) ? st::historyReplyHeight : 0;
	const auto editTop = cardBottom - composer - edit;
	_editBar->setGeometry(cardLeft, editTop, cardWidth, edit);
	_editCancel->moveToRight(0, 0);
	const auto preview = _linkPreview ? st::historyReplyHeight : 0;
	const auto cardTop = editTop - preview;
	_previewBar->setGeometry(cardLeft, cardTop, cardWidth, preview);
	_previewCancel->moveToRight(0, 0);
	_mentions->moveToBottom(cardTop, cardLeft, cardWidth);
	_mentions->raise();
	const auto card = QRect(
		cardLeft,
		cardTop,
		cardWidth,
		cardBottom - cardTop);
	if (_card != card) {
		_card = card;
		_dock->setGeometry(card.marginsAdded(_dockShadow.extend()));
		_dock->update();
	}
	_dock->setVisible(!_composer->isHidden());

	// The messages end where the card starts, the newest a little above
	// it, so around the card only the wallpaper shows; across that gap
	// they fade out rather than end on a line. The theme panel covers
	// the card while it's open.
	const auto docked = !_composer->isHidden();
	auto bottom = docked ? (height() - cardTop) : 0;
	auto skip = st::historyComposeDockSkip;
	if (const auto panel = _chooseTheme.get()) {
		panel->resizeToWidth(contentWidth);
		panel->moveToLeft(_leftInset, height() - panel->height());
		panel->raise();
		bottom = panel->height();
		skip = 0;
	}
	const auto fade = (docked && !_chooseTheme) ? skip : 0;
	_scrollFade->setGeometry(
		_leftInset,
		height() - bottom - fade,
		contentWidth,
		fade);
	_scrollFade->setVisible(fade > 0);
	const auto &groupPadding = st::historyGroupCallBarPadding;
	const auto groupCall = _groupCallBar->isHidden()
		? 0
		: st::historyGroupCallBarHeight;
	const auto gap = st::historyTopDockSkip;
	const auto groupTop = barHeight + topDock.top();
	_groupCallBar->setGeometry(topLeft, groupTop, topWidth, groupCall);
	const auto pinned = _pinnedBar->isHidden()
		? 0
		: st::historyPinnedBarHeight;
	const auto pinnedTop = groupTop + (groupCall ? (groupCall + gap) : 0);
	_pinnedBar->setGeometry(topLeft, pinnedTop, topWidth, pinned);
	auto cards = std::vector<QRect>();
	if (groupCall) {
		cards.push_back(_groupCallBar->geometry());
	}
	if (pinned) {
		cards.push_back(_pinnedBar->geometry());
	}
	auto topCard = QRect();
	for (const auto &card : cards) {
		topCard = topCard.united(card);
	}
	if (_topCard != topCard || _topCards != cards) {
		_topCard = topCard;
		_topCards = cards;
		_topDock->setGeometry(topCard.marginsAdded(_dockShadow.extend()));
		_topDock->update();
	}
	_topDock->setVisible(!_topBar->isHidden() && !cards.empty());
	_groupCallJoin->moveToRight(
		groupPadding.right(),
		(st::historyGroupCallBarHeight - _groupCallJoin->height()) / 2);
	const auto groupLabelWidth = std::max(
		topWidth
			- groupPadding.left()
			- groupPadding.right()
			- _groupCallJoin->width(),
		1);
	_groupCallTitle->resizeToWidth(groupLabelWidth);
	_groupCallStatus->resizeToWidth(groupLabelWidth);
	_groupCallTitle->moveToLeft(groupPadding.left(), groupPadding.top());
	_groupCallStatus->moveToLeft(
		groupPadding.left(),
		st::historyGroupCallBarStatusTop);
	_scroll->setGeometry(_leftInset, 0, contentWidth, height() - bottom);
	if (_list) {
		_list->setViewport({
			.width = contentWidth,
			.height = _scroll->height(),
			.topSkip = ((cards.empty()
				? barHeight
				: (topCard.y() + topCard.height()))
				+ st::historyTopDockSkip),
			.bottomSkip = skip,
		});
	}
	moveJumpDown();
}

void Widget::refreshBackground() {
	_backgroundTimer.cancel();
	if (width() > 0 && height() > 0) {
		_background = Window::Theme::PrepareWallpaper(_wallpaper, size());
		refreshBlur();
		update();
	}
}

// The theme's own backdrop is smooth already, nothing to blur.
void Widget::refreshBlur() {
	using Type = Window::Theme::Wallpaper::Type;
	const auto backdrop = (_wallpaper.type == Type::Default)
		&& Window::Theme::HasBackdrop();
	_blurred = (_blur && !backdrop)
		? Window::Theme::BlurWallpaper(_background)
		: QImage();
	applyBlur();
}

void Widget::applyBlur() {
	if (_list) {
		const auto scale = _blurred.isNull()
			? 1.
			: (width() / float64(_blurred.width()));
		_list->setBlurredBackground(_blurred, this, scale);
	}
}

void Widget::paintEvent(QPaintEvent *e) {
	auto p = QPainter(this);
	paintBackground(p, e->rect());
	if (!_emptyText.isEmpty()) {
		paintEmpty(p);
	}
}

void Widget::paintBackground(QPainter &p, QRect clip) {
	// The theme's own wallpaper is its backdrop, joined with the panels'.
	using Type = Window::Theme::Wallpaper::Type;
	if (_wallpaper.type == Type::Default && Window::Theme::HasBackdrop()) {
		Window::Theme::PaintBackdrop(p, this, clip);
		return;
	}
	if (_background.isNull() && width() > 0 && height() > 0) {
		_background = Window::Theme::PrepareWallpaper(_wallpaper, size());
		refreshBlur();
	}
	const auto ratio = _background.devicePixelRatio();
	if (_background.size() == size() * ratio) {
		const auto target = QRectF(clip);
		p.drawImage(
			target,
			_background,
			QRectF(target.topLeft() * ratio, target.size() * ratio));
	} else {
		auto hq = PainterHighQualityEnabler(p);
		p.drawImage(rect(), _background);
	}
}

void Widget::setupScrollFade() {
	_scrollFade->setAttribute(Qt::WA_TransparentForMouseEvents);
	_scrollFade->paintRequest(
	) | rpl::on_next([=] {
		const auto geometry = _scrollFade->geometry();
		const auto ratio = style::DevicePixelRatio();
		auto image = QImage(
			geometry.size() * ratio,
			QImage::Format_ARGB32_Premultiplied);
		image.setDevicePixelRatio(ratio);
		image.fill(Qt::transparent);
		{
			// The wallpaper under it, from clear at the top to whole at
			// the bottom.
			auto q = QPainter(&image);
			q.translate(-geometry.topLeft());
			paintBackground(q, geometry);
			q.resetTransform();
			q.setCompositionMode(QPainter::CompositionMode_DestinationIn);
			auto mask = QLinearGradient(0., 0., 0., geometry.height());
			mask.setColorAt(0., QColor(0, 0, 0, 0));
			mask.setColorAt(1., QColor(0, 0, 0, 255));
			q.fillRect(QRect(QPoint(), geometry.size()), mask);
		}
		QPainter(_scrollFade).drawImage(0, 0, image);
	}, _scrollFade->lifetime());
}

// Signal-Desktop's UniversalTimerNotification in a chat we haven't
// written in, see Store::apply_default_timer in the core.
QString Widget::emptyText() const {
	if (_id.isEmpty()) {
		return u"Select a chat to start messaging"_q;
	}
	const auto timer = _session->service()->phoneSettings().defaultTimer;
	const auto conversation = _session->conversation(_id);
	return (timer
			&& _list
			&& _list->empty()
			&& conversation
			&& !conversation->group
			&& !conversation->expireTimer
			&& conversation->canWrite())
		? u"The disappearing message time will be set to %1 when you "
			"message them."_q.arg(Ui::FormatDuration(timer))
		: QString();
}

void Widget::refreshEmptyText() {
	const auto text = emptyText();
	if (_emptyText != text) {
		_emptyText = text;
		update();
	}
}

void Widget::paintEmpty(QPainter &p) {
	const auto &padding = st::msgServicePadding;
	const auto &margin = st::msgServiceMargin;
	const auto &font = st::msgServiceFont;
	const auto contentWidth = width() - _leftInset - _rightInset;
	const auto flags = Qt::AlignHCenter | Qt::TextWordWrap;
	const auto available = std::max(
		contentWidth
			- margin.left()
			- margin.right()
			- padding.left()
			- padding.right(),
		1);
	const auto size = QFontMetrics(font->f).boundingRect(
		QRect(0, 0, available, height()),
		flags,
		_emptyText).size();
	const auto text = QRect(
		_leftInset + (contentWidth - size.width()) / 2,
		(height() - size.height()) / 2,
		size.width(),
		size.height());
	const auto pill = text.marginsAdded(padding);
	{
		const auto radius = std::min(st::msgServiceRadius, pill.height() / 2);
		auto shape = QPainterPath();
		shape.addRoundedRect(pill, radius, radius);
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		// Like the pills in the chat.
		if (st::msgServiceBg->c.alpha() == 255) {
			p.setBrush(st::msgInShadow);
			p.drawPath(shape.translated(0, st::msgShadow));
		}
		if (!_blurred.isNull() && st::msgServiceBg->c.alpha() < 255) {
			Window::Theme::PaintFrost(
				p,
				shape,
				_blurred,
				QPointF(),
				width() / float64(_blurred.width()));
		}
		p.setBrush(st::msgServiceBg);
		p.drawPath(shape);
	}
	p.setFont(font);
	p.setPen(st::msgServiceFg);
	p.drawText(text, flags, _emptyText);
}

} // namespace History
