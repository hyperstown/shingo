// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/object_ptr.h"
#include "base/timer.h"
#include "base/unique_qptr.h"
#include "data/data_text.h"
#include "window/window_wallpaper.h"
#include "ui/effects/animations.h"
#include "ui/rp_widget.h"
#include "ui/widgets/shadow.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class AbstractButton;
class BoxContent;
class FlatButton;
class FlatLabel;
class IconButton;
class RoundButton;
class IconButtonWithText;
class InputField;
class PopupMenu;
class ScrollArea;
} // namespace Ui

namespace ChatHelpers {
class EmojiButton;
class EmojiPanel;
} // namespace ChatHelpers

namespace Media {
struct VoiceRecording;
} // namespace Media

namespace History {

class ChooseTheme;
class JumpDownButton;
class ListWidget;
class PinnedBar;
class SendButton;
class MentionsPanel;
class VoiceRecordBar;
struct SendFilesOptions;

// The right column: one conversation with its composer.
class Widget final : public Ui::RpWidget {
public:
	Widget(
		QWidget *parent,
		not_null<Data::Session*> session,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox);

	void showConversation(const QString &id);
	// Scrolls to a message of the open chat, loading older ones first.
	void showMessage(int64 messageId);
	// Telegram's "Select theme" under the chat, for Signal's chat color.
	void showChooseTheme();
	[[nodiscard]] const QString &conversationId() const;

	// The chat header and its info button toggle the info column.
	[[nodiscard]] rpl::producer<> infoToggleRequests() const;
	// The search button: search messages in this chat.
	[[nodiscard]] rpl::producer<> searchRequests() const;
	// The call button, or a video call from the menu; in a group, joining
	// its call.
	[[nodiscard]] rpl::producer<bool> callRequests() const;
	// How many are in the group's call, 0 for none or if we're in it.
	void setGroupCall(int participants);
	// The chat a search is limited to, which keeps our button pressed.
	void setSearchInChat(const QString &id);
	// Without a chat list next to it there is nowhere to search.
	void setSearchAvailable(bool available);
	// The chat was deleted from its menu.
	[[nodiscard]] rpl::producer<> closeRequests() const;
	// A mention was clicked: the person's id.
	[[nodiscard]] rpl::producer<QString> profileRequests() const;
	// "Message" on a shared contact: the chat to open.
	[[nodiscard]] rpl::producer<QString> chatRequests() const;
	void setInfoShown(bool shown);
	// What the chat list's card on the left and the info card on the
	// right cover, floating over the chat: the messages and the chat's
	// own cards stay clear of them.
	void setInsets(int left, int right);
	// The window's buttons in the header, at its sides.
	void setTitleControlsSkip(int left, int right);
	void showMedia(Data::MediaGallery gallery);
	void openViewOnce(const Data::Message &message);
	void confirmDeleteChat();

protected:
	void paintEvent(QPaintEvent *e) override;
	void dragEnterEvent(QDragEnterEvent *e) override;
	void dragMoveEvent(QDragMoveEvent *e) override;
	void dropEvent(QDropEvent *e) override;

private:
	void setupTopBar();
	void showMenu();
	void hideChooseTheme();
	// Bubbles and wallpaper from the chat's theme, or the one being tried.
	void refreshTheme();
	void confirmClearHistory();
	void createList();
	void setupComposer();
	void setupDock();
	void setupTopDock();
	void setupEditBar();
	void setupMentions();
	// What we reply to, with a picture of it for the quote.
	[[nodiscard]] Data::OutgoingQuote replyQuote() const;
	void refreshEditBar();
	void paintLinkPreview(QPainter &p, int width);
	void setupLinkPreview();
	void checkLinkPreview();
	void clearLinkPreview();
	// The staged preview, if it goes with `text`; it's no longer staged.
	[[nodiscard]] auto takeLinkPreview(const Data::FormattedText &text)
		-> std::optional<Data::OutgoingLinkPreview>;
	void startEditing(const Data::Message &message);
	void cancelEditing();
	void startReplying(const Data::Message &message);
	void cancelReplying();
	void chooseForwardTarget(const Data::Message &message);
	void confirmDelete(const Data::Message &message);
	void setupPinnedBar();
	void applyPins(std::vector<Data::PinnedMessage> pins);
	void choosePinDuration(const Data::Message &message);
	void confirmUnpin(const Data::Message &message);
	// In a group, those who may edit its details pin.
	[[nodiscard]] bool canPin() const;
	void updateGeometry();
	void updateTitle();
	[[nodiscard]] bool canSend() const;
	// Asks first when safety numbers in the chat changed after the user
	// verified them; returns whether it asked.
	[[nodiscard]] bool confirmSafety(Fn<void()> send);
	void askAboutHeldUp();
	void send();
	void showAttachMenu();
	void showReactionPicker(int64 messageId, QPoint globalPosition);
	void updateSendType();
	void startRecording(QPoint pressPosition);
	void sendVoice(Media::VoiceRecording recording);
	// Lets the user pick files to send; `filter` as in QFileDialog.
	void chooseFiles(const QString &filter = QString());
	void showTimerMenu();
	// Reads them off the main thread, then asks to send them.
	void sendFiles(Fn<std::vector<Data::OutgoingFile>()> read);
	void sendChosenFiles(const QString &id, SendFilesOptions options);
	void sendPreparedFiles(
		const QString &id,
		std::vector<Data::OutgoingFile> files,
		bool viewOnce);
	[[nodiscard]] bool sendMimeData(not_null<const QMimeData*> data);
	// Tells what was read when that changes, but not at every step of
	// scrolling through it.
	void checkSeen();
	void readSeen();
	void setupJumpDown();
	void updateJumpDown();
	void moveJumpDown();
	void refreshBackground();
	// The wallpaper blurred for frosted bubbles, when that's on.
	void refreshBlur();
	void applyBlur();
	// What an empty chat says, or none that's open.
	[[nodiscard]] QString emptyText() const;
	void refreshEmptyText();
	void paintEmpty(QPainter &p);
	// The wallpaper, or the theme's backdrop, in `clip`.
	void paintBackground(QPainter &p, QRect clip);
	void setupScrollFade();
	[[nodiscard]] int composerHeight() const;
	[[nodiscard]] Data::FormattedText composedText() const;
	void updateStatus();
	void updateRequest();
	void layoutRequest(int width);
	// Says so when the text is longer than Signal takes.
	[[nodiscard]] bool tooLong(const Data::FormattedText &text);

	const not_null<Data::Session*> _session;
	const Fn<void(object_ptr<Ui::BoxContent>)> _showBox;
	QString _id;

	not_null<Ui::RpWidget*> _topBar;
	const not_null<Ui::RpWidget*> _topBarShadow;
	// The chat's name and status, which open its info; the rest of the
	// header moves the window.
	const not_null<Ui::AbstractButton*> _titleButton;
	not_null<Ui::FlatLabel*> _title;
	not_null<Ui::FlatLabel*> _status;
	// Before the status while someone types.
	not_null<Ui::RpWidget*> _typingDots;
	Ui::Animations::Basic _typingAnimation;
	not_null<Ui::IconButton*> _infoToggle;
	not_null<Ui::IconButton*> _searchButton;
	not_null<Ui::IconButton*> _callButton;
	not_null<Ui::RpWidget*> _groupCallBar;
	not_null<Ui::FlatLabel*> _groupCallTitle;
	not_null<Ui::FlatLabel*> _groupCallStatus;
	not_null<Ui::RoundButton*> _groupCallJoin;
	not_null<PinnedBar*> _pinnedBar;
	// The chat's pinned messages, for their menu items.
	base::flat_set<int64> _pinnedIds;
	not_null<Ui::IconButton*> _menuToggle;
	rpl::event_stream<> _infoToggleRequests;
	rpl::event_stream<> _searchRequests;
	rpl::event_stream<bool> _callRequests;
	rpl::event_stream<> _closeRequests;
	QString _searchInChat;
	rpl::event_stream<QString> _profileRequests;
	rpl::event_stream<QString> _chatRequests;
	not_null<Ui::ScrollArea*> _scroll;
	// The messages fade into the wallpaper across it, where they end
	// over the composer's card.
	not_null<Ui::RpWidget*> _scrollFade;
	ListWidget *_list = nullptr;
	base::Timer _readTimer;
	not_null<JumpDownButton*> _jumpDown;
	bool _jumpDownShown = false;
	Ui::Animations::Simple _jumpDownAnimation;
	// The card the composer and the bars over it float on, with its
	// shadow, over the messages.
	not_null<Ui::RpWidget*> _dock;
	Ui::BoxShadow _dockShadow;
	QRect _card;
	// The same for the header and the bars under it.
	not_null<Ui::RpWidget*> _topDock;
	QRect _topCard;
	// The bars under the header, each on a card of its own.
	std::vector<QRect> _topCards;
	int _leftInset = 0;
	int _rightInset = 0;
	int _titleControlsLeft = 0;
	int _titleControlsRight = 0;
	not_null<Ui::RpWidget*> _composer;
	not_null<Ui::IconButton*> _attach;
	not_null<Ui::InputField*> _field;
	not_null<Ui::IconButtonWithText*> _timer;
	not_null<ChatHelpers::EmojiButton*> _emoji;
	not_null<SendButton*> _send;
	not_null<Ui::FlatButton*> _unblock;
	not_null<Ui::FlatButton*> _relink;
	// A message request asks this instead of the composer.
	not_null<Ui::RpWidget*> _request;
	not_null<Ui::FlatLabel*> _requestText;
	not_null<Ui::FlatButton*> _requestBlock;
	not_null<Ui::FlatButton*> _requestDelete;
	not_null<Ui::FlatButton*> _requestAccept;
	not_null<Ui::RpWidget*> _editBar;
	not_null<Ui::IconButton*> _editCancel;
	// Over the edit or reply bar when there's both.
	not_null<Ui::RpWidget*> _previewBar;
	not_null<Ui::IconButton*> _previewCancel;
	std::optional<Data::Message> _editing;
	std::optional<Data::Message> _replyTo;

	// Telegram's preview of a link being written, sent along with it.
	struct LinkPreview {
		QString url;
		bool loading = true;
		Data::OutgoingLinkPreview data;
		QImage thumbnail;
	};
	std::optional<LinkPreview> _linkPreview;
	// Links whose preview was closed, or that have none, until the
	// field is empty again.
	base::flat_set<QString> _linkPreviewExcluded;
	base::Timer _linkPreviewTimer;
	std::vector<QString> _approvedSafety;
	QPointer<Ui::BoxContent> _safetyBox;

	base::unique_qptr<Ui::PopupMenu> _menu;
	base::unique_qptr<ChatHelpers::EmojiPanel> _emojiPanel;
	base::unique_qptr<ChatHelpers::EmojiPanel> _reactionPanel;
	base::unique_qptr<MentionsPanel> _mentions;
	// How many members the group had when they were last loaded.
	int _mentionMembers = -1;
	base::unique_qptr<VoiceRecordBar> _recordBar;
	base::unique_qptr<ChooseTheme> _chooseTheme;
	std::optional<QString> _themePreview;
	Window::Theme::Wallpaper _wallpaper;
	QImage _background; // The wallpaper as big as it was last drawn.
	QImage _blurred;
	bool _blur = false;
	base::Timer _backgroundTimer;
	QString _emptyText;

};

} // namespace History
