// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/unique_qptr.h"
#include "base/weak_ptr.h"
#include "data/data_types.h"
#include "window/window_chat_theme.h"
#include "ui/effects/animations.h"
#include "ui/rp_widget.h"
#include "ui/text/text.h"
#include "styles/style_basic.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class PopupMenu;
} // namespace Ui

namespace Media {
class GifPlayer;
} // namespace Media

namespace History {

// The messages of one conversation, laid out as bubbles.
class ListWidget final : public Ui::RpWidget, public base::has_weak_ptr {
public:
	ListWidget(
		QWidget *parent,
		not_null<Data::Session*> session,
		const QString &conversationId);

	// How much of the list shows, with room over the oldest message and
	// under the newest for what floats over it. What was in view stays.
	struct Viewport {
		int width = 0;
		int height = 0;
		int topSkip = 0;
		int bottomSkip = 0;
	};
	void setViewport(const Viewport &viewport);
	void setVisibleTopBottom(int top, int bottom);
	// Our bubbles in the chat's theme, or the palette's without one.
	void setBubbleColors(
		std::optional<Window::Theme::BubbleColors> colors);
	// Dates and notices over a wallpaper of the chat's own.
	void setServiceBg(std::optional<QColor> color);
	// The chat's wallpaper blurred, for bubbles and notices to frost it
	// where their color lets it through: it covers `owner`, a pixel of it
	// `scale` logical pixels. Null for none.
	void setBlurredBackground(
		QImage image,
		QWidget *owner,
		float64 scale);

	// Where the part in view has to start: messages were loaded, came or
	// changed, or we go to one.
	[[nodiscard]] rpl::producer<int> scrollRequests() const;
	// Other messages may be in view, or there may be more below them.
	[[nodiscard]] rpl::producer<> viewChanges() const;
	// Loaded, and the chat has nothing in it.
	[[nodiscard]] bool empty() const;
	// The newest message in view to its end, which counts as read then.
	[[nodiscard]] int64 readSeen();
	// Whether there's enough below what's in view to offer going there.
	[[nodiscard]] bool canJumpDown() const;
	// To where it wasn't read yet if that's further down, else to the
	// newest message.
	void jumpDown();
	void jumpTo(int64 messageId);

	// A downloaded photo, video or sticker the user clicked.
	[[nodiscard]] rpl::producer<Data::MediaGallery> mediaOpenRequests() const;
	[[nodiscard]] rpl::producer<Data::Message> editRequests() const;
	[[nodiscard]] rpl::producer<Data::Message> deleteRequests() const;
	[[nodiscard]] rpl::producer<Data::Message> replyRequests() const;
	// A mention was clicked: the person's id.
	[[nodiscard]] rpl::producer<QString> profileRequests() const;
	[[nodiscard]] rpl::producer<Data::Message> forwardRequests() const;
	// A call in the chat was clicked: call back, with video if it had it.
	[[nodiscard]] rpl::producer<bool> callRequests() const;
	// "View votes" under a poll.
	[[nodiscard]] rpl::producer<Data::Message> pollVotesRequests() const;
	// A shared contact's card was clicked.
	[[nodiscard]] rpl::producer<Data::Message> contactRequests() const;
	// "Message" under a shared contact.
	[[nodiscard]] rpl::producer<Data::Message> contactChatRequests() const;
	// A view-once photo or video, downloaded, was clicked.
	[[nodiscard]] rpl::producer<Data::Message> viewOnceRequests() const;
	// Pin or Unpin in a message's menu.
	[[nodiscard]] rpl::producer<Data::Message> pinRequests() const;
	[[nodiscard]] rpl::producer<Data::Message> unpinRequests() const;
	// Which messages are pinned, for their menu.
	void setPinned(base::flat_set<int64> ids);
	[[nodiscard]] rpl::producer<Data::Message> editHistoryRequests() const;
	// The button for any emoji in a message's reactions was clicked.
	struct ReactionPickerRequest {
		int64 messageId = 0;
		QPoint globalPosition;
	};
	[[nodiscard]] auto reactionPickerRequests() const
		-> rpl::producer<ReactionPickerRequest>;
	// Reacts to a message with `emoji`, or takes our reaction back if it
	// was that.
	void react(int64 messageId, const QString &emoji);

	// Our newest message that can still be edited, for the Up key.
	[[nodiscard]] std::optional<Data::Message> lastEditable() const;

protected:
	void paintEvent(QPaintEvent *e) override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void mouseReleaseEvent(QMouseEvent *e) override;
	void contextMenuEvent(QContextMenuEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	struct Media {
		Data::Attachment data;
		// Relative to the bubble.
		QRect rect;
	};
	// A link's preview under the text, like Telegram's.
	struct Preview {
		Ui::Text::String title;
		Ui::Text::String description;
		ClickHandlerPtr link;
		// The picture spans the block under the text, not beside it.
		bool large = false;
		// The block, relative to the bubble.
		QRect rect;
		// Relative to the block; empty without one.
		QRect photo;
		int textWidth = 0;
		int titleLines = 0;
		int descriptionLines = 0; // -1 for all of it.
	};
	// A poll in the bubble, like Signal-Desktop's PollMessageContents.
	struct PollOption {
		Ui::Text::String text;
		// The row, relative to the bubble.
		QRect rect;
		int votes = 0;
		bool chosen = false;
	};
	struct PollView {
		Ui::Text::String question;
		std::vector<PollOption> options;
		// The block and the "View votes" under it, relative to the bubble.
		QRect rect;
		QRect footer;
		int voters = 0;
		bool canVote = false;
	};
	// A shared contact in the bubble, like Signal-Desktop's
	// EmbeddedContact: its photo, name and first number, then "Message"
	// under them when they're on Signal.
	struct ContactView {
		Ui::Text::String name;
		QString details;
		// The card and the button under it, relative to the bubble.
		QRect rect;
		QRect button;
	};
	struct Element {
		Data::Message data;
		Ui::Text::String text;
		QString time;
		// "Unread messages" and the day go over the message.
		bool unreadBar = false;
		QString dayTitle;
		bool attachedTop = false;
		bool attachedBottom = false;
		// Group messages from others show who wrote them.
		bool showName = false;
		bool showUserpic = false;
		// A lone sticker is shown without a bubble.
		bool sticker = false;
		std::vector<Media> media;
		// Album tiles beyond those shown, counted on the last one.
		int albumMore = 0;
		int top = 0;
		int bottom = 0;
		QRect bubble;
		// Where the caption starts, relative to the bubble.
		int textTop = 0;
		// The block showing what this replies to, relative to the bubble.
		QRect quoteRect;
		// One per reaction, relative to the bubble.
		std::vector<QRect> reactionRects;
		// A call's time and how long it was.
		QString callStatus;
		std::optional<Preview> preview;
		std::optional<PollView> poll;
		std::optional<ContactView> contact;
		// A view-once photo or video shows as a row like a file's, without
		// its picture; relative to the bubble.
		bool viewOnce = false;
		QRect viewOnceRect;
	};
	struct Hit {
		int element = -1;
		int media = -1;
		bool quote = false;
		int reaction = -1;
		ClickHandlerPtr link; // In the text.
		bool call = false;
		int pollOption = -1;
		bool pollVotes = false;
		bool contact = false;
		bool contactMessage = false;
		bool viewOnce = false;
		// A notice that a message was pinned.
		bool notice = false;
		// The mark of a message that wasn't sent.
		bool sendAgain = false;

		friend inline bool operator==(const Hit &, const Hit &) = default;
	};

	// What stays where it is as the messages are laid out again: the end
	// of the chat, or else the first message in view, or the next one if
	// that's gone.
	struct View {
		bool newest = false;
		int64 id = 0;
		int shift = 0; // Of its bubble from the top of what's in view.
		int top = 0;
	};

	[[nodiscard]] Element makeElement(const Data::Message &message) const;
	[[nodiscard]] bool isGroup() const;
	[[nodiscard]] bool canWrite() const;
	void setReachable(bool reachable);
	// The messages are in the order of their ids: the first one not
	// before it, and the one with it or -1.
	[[nodiscard]] int indexFrom(int64 id) const;
	[[nodiscard]] int indexOf(int64 id) const;
	void request(Data::MessagesPage page);
	void loadMore();
	void applySlice(Data::MessagesSlice &&slice);
	// Where it shows after `slice` took the place of all messages.
	[[nodiscard]] int openingTop(const Data::MessagesSlice &slice);
	void addMessage(const Data::Message &message);
	void updateMessage(const Data::Message &message);
	void removeMessage(int64 id);
	[[nodiscard]] bool canEdit(const Data::Message &message) const;
	void refreshGrouping(int from = 0);
	// For a new unread message before the one at `index`.
	void refreshUnreadBar(int64 id, int index);
	void setUnreadFrom(int64 id);
	[[nodiscard]] bool active() const;
	// Takes the size the messages have now, scrolled to `top` or with what
	// was in view staying there.
	void updateSize(QSize size, std::optional<int> top = std::nullopt);
	[[nodiscard]] int viewTop() const;
	void viewUpdated();
	// Highlights a message we jump to; returns where it shows.
	[[nodiscard]] int showJumpTarget(int index);
	// Regroups (with `regroup`) and lays out the messages from `index` on,
	// right away or once a batch of events is handled: catching up adds
	// them by thousands, to the end.
	void relayoutFrom(int index, bool regroup);
	void applyPendingLayout();
	[[nodiscard]] int layout(int width, int from = 0);
	void layoutElement(Element &element, int width, int top) const;
	[[nodiscard]] int layoutPreview(
		Preview &preview,
		const Data::LinkPreview &data,
		int width) const;
	[[nodiscard]] static int PreviewNaturalWidth(
		const Preview &preview,
		const Data::LinkPreview &data);

	void requestImage(const Data::Attachment &attachment);
	// Plays the GIFs in view while the window is active, stops the rest.
	void refreshGifs();
	void requestThumbnail(const QString &path);
	void imageReady(int64 attachmentId, QImage image);
	void updateLoadingAnimation();
	[[nodiscard]] Hit hitTest(QPoint point) const;
	[[nodiscard]] const Media *media(Hit hit) const;
	void activate(const Data::Attachment &attachment);
	[[nodiscard]] Data::MediaGallery albumOf(
		const Data::Attachment &attachment) const;
	[[nodiscard]] QRect failedMarkRect(const Element &element) const;
	void activate(const Hit &hit);
	// Shows more of a long text.
	void readMore(int index);
	void saveAs(const Data::Attachment &attachment);

	void paintDay(
		QPainter &p,
		const QString &title,
		int top,
		const style::color &fg) const;
	void paintService(Painter &p, const Element &element) const;
	void paintElement(Painter &p, const Element &element) const;
	void paintBubble(QPainter &p, const Element &element) const;
	void paintQuote(QPainter &p, const Element &element) const;
	void paintFrost(
		QPainter &p,
		const QPainterPath &path,
		const QColor &color) const;
	void paintFrost(
		QPainter &p,
		const style::icon &icon,
		QPoint position,
		const QColor &color) const;
	void paintPreview(Painter &p, const Element &element) const;
	// Lays out the poll's rows within `width`; returns its height.
	[[nodiscard]] int layoutPoll(PollView &poll, int width) const;
	void paintPoll(Painter &p, const Element &element) const;
	void votePoll(const Element &element, int option);
	void paintContact(Painter &p, const Element &element) const;
	void paintViewOnce(Painter &p, const Element &element) const;
	void clickViewOnce(const Data::Message &message);
	// A circle cut from the photo, or the initials without one.
	void paintContactPhoto(
		QPainter &p,
		const Data::SharedContact &contact,
		QRect rect) const;
	void paintPreviewPhoto(
		QPainter &p,
		const Data::Attachment &image,
		QRect rect,
		QColor placeholder) const;
	void paintReactions(QPainter &p, const Element &element) const;
	void paintCall(Painter &p, const Element &element) const;
	void toggleReaction(const Data::Message &message, const QString &emoji);
	void paintHighlight(QPainter &p, const Element &element) const;
	[[nodiscard]] const QImage &preparedVisual(
		const Element &element,
		const Media &media,
		const QImage &source) const;
	void paintVisual(
		QPainter &p,
		const Element &element,
		const Media &media) const;
	void paintFile(
		Painter &p,
		const Element &element,
		const Media &media) const;
	// A video's play button and length over its picture.
	void paintVideoInfo(
		QPainter &p,
		const Element &element,
		const Media &media) const;

	// Where the parts of a voice message or audio file are, in the list.
	struct AudioParts {
		QRect circle;
		// The waveform, or an audio file's seek bar while it plays.
		QRect bar;
		// The playback rate, while a voice message plays.
		QRect rate;
	};
	[[nodiscard]] AudioParts audioParts(
		const Element &element,
		const Media &media) const;
	// Its length, what's left of it while it plays, or its size.
	[[nodiscard]] QString audioStatus(
		const Element &element,
		const Media &media) const;
	void paintAudio(
		Painter &p,
		const Element &element,
		const Media &media) const;
	void clickAudio(const Element &element, const Media &media, QPoint point);
	void repaintAudio();
	void playNextVoice(int64 messageId);
	void paintProgress(
		QPainter &p,
		QRect circle,
		const Element &element,
		const Data::Attachment &attachment,
		QColor fg) const;
	void paintDate(Painter &p, const Element &element) const;
	void paintStatus(
		QPainter &p,
		const Element &element,
		int right,
		int top,
		bool inverted) const;

	using BubbleColors = Window::Theme::BubbleColors;
	// Our bubbles' color: the theme's, or the palette's `fallback`.
	[[nodiscard]] QColor outColor(
		const style::color &fallback,
		QColor BubbleColors::*field) const;
	// The themed fill where it reaches `y`.
	[[nodiscard]] QColor themedBubbleColorAt(int y) const;

	const not_null<Data::Session*> _session;
	const QString _conversationId;
	const Fn<void()> _repaint;
	std::vector<Element> _elements;
	// The page we wait for: answers to anything asked before are late.
	std::optional<Data::MessagesPage> _loading;
	// Whether the chat has nothing before the messages here, or after.
	bool _haveOldest = false;
	bool _haveNewest = false;
	bool _reachable = true;
	int _regroupFrom = -1;
	int _relayoutFrom = -1;
	int _topSkip = 0;
	int _bottomSkip = 0;
	int _visibleTop = 0;
	int _visibleBottom = 0;
	View _view;
	bool _resizing = false; // What's in view isn't settled yet.
	int64 _newestSeen = 0;
	int64 _readTill = 0;
	int64 _unreadFrom = 0; // The unread bar is over the first from here on.
	std::optional<BubbleColors> _bubbleColors;
	std::optional<QColor> _serviceBg;
	QImage _blurred;
	QPointer<QWidget> _blurOwner;
	float64 _blurScale = 1.;
	style::owned_color _linkColor = style::owned_color(QColor());
	style::TextPalette _themedPalette;

	// A photo or sticker as shown, and what it was made for.
	struct Prepared {
		QImage image;
		qint64 source = 0;
		QSize size;
		QRect bubble; // Relative to the photo.
		bool attachedTop = false;
		bool attachedBottom = false;
	};

	// A link preview's picture as shown.
	struct PreparedPhoto {
		QImage image;
		qint64 source = 0;
		QSize size;
	};

	base::flat_map<int64, QImage> _images;
	// GIFs playing in view: their player, once read, and latest frame.
	struct Gif {
		std::unique_ptr<::Media::GifPlayer> player;
		QImage frame;
	};
	base::flat_map<int64, Gif> _gifs;
	mutable base::flat_map<int64, Prepared> _prepared;
	mutable base::flat_map<int64, PreparedPhoto> _previewPhotos;
	mutable base::flat_map<int64, QImage> _blurs;
	base::flat_set<int64> _decoding;
	base::flat_map<QString, QImage> _thumbnails;
	int64 _jumpTarget = 0;
	// How much of a long text shows, once "Read more" was clicked.
	base::flat_map<int64, int> _textLimits;
	int64 _highlighted = 0;
	Ui::Animations::Simple _highlight;
	// What the audio player played when the list last looked.
	int64 _audioAttachmentId = 0;
	Ui::Animations::Basic _loadingAnimation;

	Hit _over;
	Hit _pressed;
	base::unique_qptr<Ui::PopupMenu> _menu;

	rpl::event_stream<int> _scrollRequests;
	rpl::event_stream<> _viewChanges;
	rpl::event_stream<Data::MediaGallery> _mediaOpenRequests;
	rpl::event_stream<Data::Message> _editRequests;
	rpl::event_stream<Data::Message> _deleteRequests;
	rpl::event_stream<Data::Message> _replyRequests;
	rpl::event_stream<QString> _profileRequests;
	rpl::event_stream<Data::Message> _forwardRequests;
	rpl::event_stream<bool> _callRequests;
	rpl::event_stream<Data::Message> _pollVotesRequests;
	rpl::event_stream<Data::Message> _contactRequests;
	rpl::event_stream<Data::Message> _contactChatRequests;
	rpl::event_stream<Data::Message> _viewOnceRequests;
	rpl::event_stream<Data::Message> _pinRequests;
	rpl::event_stream<Data::Message> _unpinRequests;
	base::flat_set<int64> _pinned;
	rpl::event_stream<Data::Message> _editHistoryRequests;
	rpl::event_stream<ReactionPickerRequest> _reactionPickerRequests;

};

} // namespace History
