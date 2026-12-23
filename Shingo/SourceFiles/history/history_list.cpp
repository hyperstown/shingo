// This file is part of Shingo, a native Signal client.
#include "history/history_list.h"

#include "core/core_service.h"
#include "data/data_session.h"
#include "data/data_text.h"
#include "history/history_reactions.h"
#include "history/history_seen_action.h"
#include "media/media_files.h"
#include "media/media_gif.h"
#include "media/media_player.h"
#include "media/media_probe.h"
#include "ui/blurhash.h"
#include "ui/emoji_config.h"
#include "ui/format.h"
#include "ui/grouped_layout.h"
#include "ui/masked_image.h"
#include "ui/painter.h"
#include "ui/toast/toast.h"
#include "ui/userpic.h"
#include "ui/basic_click_handlers.h"
#include "ui/text/text_extended_data.h"
#include "ui/text/text_utilities.h"
#include "ui/widgets/popup_menu.h"

#include <QtCore/QBuffer>
#include <QtCore/QDate>
#include <QtCore/QFileInfo>
#include <QtCore/QStandardPaths>
#include <QtCore/QTextBoundaryFinder>
#include <QtGui/QClipboard>
#include <QtGui/QDesktopServices>
#include <QtGui/QGuiApplication>
#include <QtGui/QImageReader>
#include <QtGui/QPainterPath>
#include <QtWidgets/QFileDialog>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_history.h"
#include "styles/style_widgets.h"

namespace History {
namespace {

constexpr auto kPageSize = 50;

// Scrolls as far as it goes.
constexpr auto kToEnd = std::numeric_limits<int>::max();

// Consecutive messages from one author closer than this share a group:
// one tail, smaller inner corners, less space between them.
constexpr auto kAttachTimeout = uint64(15 * 60 * 1000);

// One turn of the spinner on loading media.
constexpr auto kSpinnerPeriod = crl::time(1200);

// Blurred previews are decoded this small and scaled up.
constexpr auto kBlurSize = 32;

// An album shows this many tiles, the last saying how many more there
// are, like Telegram's albums of at most 10.
constexpr auto kAlbumMaxTiles = 10;

// GIFs playing at once, the ones lowest in view first.
constexpr auto kMaxGifs = 4;

// A message we jump to blinks for this long.
constexpr auto kHighlightDuration = crl::time(1500);

// Signal lets you edit your messages for a day, from Signal-Desktop's
// ts/util/canEditMessage.dom.ts.
constexpr auto kEditMaxAge = int64(24 * 60 * 60 * 1000);

// Telegram's link previews show at most this many lines of text.
constexpr auto kPreviewLines = 5;
// A small picture is at least two lines tall.
constexpr auto kPreviewThumbMinLines = 2;
// Signal-Desktop's shouldUseFullSizeLinkPreviewImage.
constexpr auto kPreviewFullSizeMin = 200;

// Long texts show this many characters at first and this many more with
// each "Read more", and fold only when that hides more than the buffer;
// Signal-Desktop's MessageBodyReadMore.dom.tsx.
constexpr auto kReadMoreInitial = 800;
constexpr auto kReadMoreStep = 3000;
constexpr auto kReadMoreBuffer = 100;

const auto kReadMoreUrl = u"internal:read_more"_q;

// Whether the page takes the place of the messages shown.
[[nodiscard]] bool Replaces(Data::MessagesPage page) {
	using Type = Data::MessagesPage::Type;
	return (page.type != Type::Before) && (page.type != Type::After);
}

// The text up to about `limit` with "Read more" after it, ending on a
// whole grapheme and never inside a link, like Signal-Desktop's
// graphemeAndLinkAwareSlice; nothing when it all fits.
[[nodiscard]] std::optional<TextWithEntities> ReadMoreSlice(
		const TextWithEntities &text,
		int limit) {
	if (text.text.size() <= limit + kReadMoreBuffer) {
		return std::nullopt;
	}
	auto finder = QTextBoundaryFinder(
		QTextBoundaryFinder::Grapheme,
		text.text);
	finder.setPosition(limit);
	auto cut = finder.isAtBoundary() ? limit : finder.toNextBoundary();
	for (const auto &entity : text.entities) {
		const auto type = entity.type();
		const auto link = (type == EntityType::Url)
			|| (type == EntityType::CustomUrl)
			|| (type == EntityType::Email);
		const auto till = entity.offset() + entity.length();
		if (link && entity.offset() < cut && till > cut) {
			cut = till;
		}
	}
	if (cut < 0 || cut >= text.text.size()) {
		return std::nullopt;
	}
	auto result = Ui::Text::Mid(text, 0, cut);
	result.append(u"... "_q);
	result.append(Ui::Text::Link(u"Read more"_q, kReadMoreUrl));
	return result;
}

[[nodiscard]] bool Attached(const Data::Message &a, const Data::Message &b) {
	return !a.service
		&& !b.service
		&& (a.author == b.author)
		&& (a.outgoing == b.outgoing)
		&& (b.sentAt >= a.sentAt)
		&& (b.sentAt - a.sentAt < kAttachTimeout)
		&& (Ui::TimestampDate(a.sentAt) == Ui::TimestampDate(b.sentAt));
}

[[nodiscard]] int StatusWidth() {
	return st::msgStatusSkip + st::historyDeliveredIcon.width();
}

[[nodiscard]] int DayHeight() {
	const auto &margin = st::msgServiceMargin;
	const auto &padding = st::msgServicePadding;
	return margin.top()
		+ padding.top()
		+ st::msgServiceFont->height
		+ padding.bottom()
		+ margin.bottom();
}

[[nodiscard]] int FileHeight() {
	const auto &layout = st::msgFileLayout;
	return layout.padding.top() + layout.thumbSize + layout.padding.bottom();
}

// The size a photo or sticker is shown at, within `maxWidth`.
[[nodiscard]] QSize VisualSize(const Data::Attachment &attachment, int maxWidth) {
	const auto sticker = (attachment.kind == Data::AttachmentKind::Sticker);
	const auto box = sticker ? st::msgStickerSize : st::maxMediaSize;
	auto size = attachment.dimensions;
	if (size.isEmpty()) {
		size = QSize(box, box);
	}
	size = size.scaled(
		std::min(box, maxWidth),
		box,
		Qt::KeepAspectRatio);
	if (!sticker) {
		size = QSize(
			std::max(size.width(), std::min(st::minPhotoSize, maxWidth)),
			std::max(size.height(), st::minPhotoSize));
	}
	return size;
}

// Photos and videos shown together as an album: two or more of them.
[[nodiscard]] bool IsAlbumTile(const Data::Attachment &attachment) {
	return attachment.shownInline()
		&& (attachment.kind != Data::AttachmentKind::Sticker);
}

[[nodiscard]] int AlbumCount(const std::vector<Data::Attachment> &list) {
	return int(ranges::count_if(list, IsAlbumTile));
}

[[nodiscard]] int QuoteHeight() {
	const auto &padding = st::historyQuotePadding;
	return padding.top()
		+ st::msgNameFont->height
		+ st::normalFont->height
		+ padding.bottom();
}

[[nodiscard]] int EmojiSize() {
	return Ui::Emoji::GetSizeNormal() / style::DevicePixelRatio();
}

[[nodiscard]] int ReactionWidth(const Data::Reaction &reaction) {
	const auto &padding = st::historyReactionPadding;
	return padding.left()
		+ EmojiSize()
		+ st::historyReactionCountSkip
		+ st::historyReactionFont->width(QString::number(reaction.reactors.size()))
		+ padding.right();
}

[[nodiscard]] int ReactionHeight() {
	const auto &padding = st::historyReactionPadding;
	return padding.top() + EmojiSize() + padding.bottom();
}

[[nodiscard]] QString QuoteText(const Data::Quote &quote) {
	return quote.text.isEmpty() ? quote.media : quote.text.simplified();
}

// The tinted rounded block with a bar on the left that quotes and link
// previews are drawn in.
void PaintQuoteBox(QPainter &p, QRect rect, QColor color) {
	auto background = color;
	background.setAlphaF(st::historyQuoteBgOpacity);
	const auto radius = st::historyQuoteRadius;
	auto path = QPainterPath();
	path.addRoundedRect(QRectF(rect), radius, radius);
	auto bar = QPainterPath();
	bar.addRect(rect.x(), rect.y(), st::historyQuoteBarWidth, rect.height());
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(Qt::NoPen);
	p.setBrush(background);
	p.drawPath(path);
	p.setBrush(color);
	p.drawPath(path.intersected(bar));
}

// Big when it's wide enough and not square, like Signal-Desktop shows it.
[[nodiscard]] bool LargePreviewPhoto(const Data::Attachment &image) {
	const auto size = image.dimensions;
	const auto roughlySquare = (size.height() > 0)
		&& (std::abs(1. - size.width() / double(size.height())) < 0.05);
	return (size.width() >= kPreviewFullSizeMin)
		&& (size.height() >= kPreviewFullSizeMin)
		&& !roughlySquare;
}


[[nodiscard]] QString FileStatus(const Data::Attachment &attachment) {
	using State = Data::AttachmentState;
	const auto size = Ui::FormatSize(attachment.size);
	switch (attachment.state) {
	case State::Queued:
	case State::Downloading: return u"Downloading %1"_q.arg(size);
	case State::Uploading: return u"Uploading %1"_q.arg(size);
	case State::Failed: return u"Failed, click to retry"_q;
	default: return size;
	}
}

[[nodiscard]] QString FileTitle(const Data::Attachment &attachment) {
	using Kind = Data::AttachmentKind;
	if (!attachment.fileName.isEmpty()) {
		return attachment.fileName;
	}
	switch (attachment.kind) {
	case Kind::Video: return u"Video"_q;
	case Kind::Gif: return u"GIF"_q;
	case Kind::Voice: return u"Voice message"_q;
	case Kind::Audio: return u"Audio"_q;
	default: return u"File"_q;
	}
}

// "1.5×", for a voice message's playback rate.
[[nodiscard]] QString RateText(float64 rate) {
	return QString::number(rate) + QChar(0x00D7);
}

[[nodiscard]] QPainterPath BubblePath(
		QRectF rect,
		double topLeft,
		double topRight,
		double bottomRight,
		double bottomLeft) {
	auto path = QPainterPath();
	path.moveTo(rect.left() + topLeft, rect.top());
	path.lineTo(rect.right() - topRight, rect.top());
	path.quadTo(rect.topRight(), { rect.right(), rect.top() + topRight });
	path.lineTo(rect.right(), rect.bottom() - bottomRight);
	path.quadTo(
		rect.bottomRight(),
		{ rect.right() - bottomRight, rect.bottom() });
	path.lineTo(rect.left() + bottomLeft, rect.bottom());
	path.quadTo(rect.bottomLeft(), { rect.left(), rect.bottom() - bottomLeft });
	path.lineTo(rect.left(), rect.top() + topLeft);
	path.quadTo(rect.topLeft(), { rect.left() + topLeft, rect.top() });
	path.closeSubpath();
	return path;
}

[[nodiscard]] QPainterPath ElementBubblePath(
		QRect bubble,
		bool outgoing,
		bool attachedTop,
		bool attachedBottom) {
	const auto large = double(st::msgRadiusLarge);
	const auto small = double(st::msgRadiusSmall);
	const auto tail = !attachedBottom;
	const auto nearTop = attachedTop ? small : large;
	const auto nearBottom = attachedBottom ? small : tail ? 0. : large;
	return outgoing
		? BubblePath(bubble, large, nearTop, nearBottom, large)
		: BubblePath(bubble, nearTop, large, large, nearBottom);
}

// A photo or sticker the size it's shown, made once: scaling the image
// averages all of its pixels, unlike painting it smaller. Photos fill
// `size` and take `shape`, stickers fit inside it.
[[nodiscard]] QImage PrepareVisual(
		const QImage &source,
		QSize size,
		const QPainterPath *shape) {
	const auto ratio = style::DevicePixelRatio();
	const auto pixels = size * ratio;
	auto result = QImage(pixels, QImage::Format_ARGB32_Premultiplied);
	result.fill(Qt::transparent);
	{
		const auto scaled = source.scaled(
			pixels,
			shape ? Qt::KeepAspectRatioByExpanding : Qt::KeepAspectRatio,
			Qt::SmoothTransformation);
		auto p = QPainter(&result);
		p.drawImage(
			(pixels.width() - scaled.width()) / 2,
			(pixels.height() - scaled.height()) / 2,
			scaled);
	}
	result.setDevicePixelRatio(ratio);
	return shape ? Ui::MaskedImage(std::move(result), *shape) : result;
}

void PaintSendingClock(QPainter &p, QRect rect, QColor color) {
	auto hq = PainterHighQualityEnabler(p);
	auto pen = QPen(color);
	pen.setWidthF(st::msgSendingLine * 1.5);
	p.setPen(pen);
	p.setBrush(Qt::NoBrush);
	const auto inner = QRectF(rect).marginsRemoved(
		{ pen.widthF(), pen.widthF(), pen.widthF(), pen.widthF() });
	p.drawEllipse(inner);
	const auto center = inner.center();
	p.drawLine(center, center - QPointF(0, inner.height() * 0.3));
	p.drawLine(center, center + QPointF(inner.width() * 0.25, 0));
}

void PaintFailed(QPainter &p, QRect rect) {
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(Qt::NoPen);
	p.setBrush(st::attentionButtonFg);
	p.drawEllipse(rect);
	p.setPen(st::windowFgActive);
	p.setFont(st::semiboldFont);
	p.drawText(rect, u"!"_q, QTextOption(Qt::AlignCenter));
}

// A solid pill sits over the wallpaper like the messages, with their
// shadow under it; a see-through one has none.
void PaintServiceShadow(
		QPainter &p,
		const QPainterPath &shape,
		const QColor &bg) {
	if (bg.alpha() < 255) {
		return;
	}
	auto hq = PainterHighQualityEnabler(p);
	p.setPen(Qt::NoPen);
	p.setBrush(st::msgInShadow);
	p.drawPath(shape.translated(0, st::msgShadow));
}

} // namespace

ListWidget::ListWidget(
	QWidget *parent,
	not_null<Data::Session*> session,
	const QString &conversationId)
: RpWidget(parent)
, _session(session)
, _conversationId(conversationId)
, _repaint([=] { update(); })
, _loadingAnimation([=] { updateLoadingAnimation(); }) {
	setMouseTracking(true);
	const auto service = _session->service();
	service->messagesLoaded(
	) | rpl::filter([=](const Data::MessagesSlice &slice) {
		return (slice.conversationId == _conversationId);
	}) | rpl::on_next([=](Data::MessagesSlice &&slice) {
		applySlice(std::move(slice));
	}, lifetime());

	service->messageAdded(
	) | rpl::filter([=](const Data::Message &message) {
		return (message.conversationId == _conversationId);
	}) | rpl::on_next([=](const Data::Message &message) {
		addMessage(message);
	}, lifetime());

	service->messageUpdated(
	) | rpl::filter([=](const Data::Message &message) {
		return (message.conversationId == _conversationId);
	}) | rpl::on_next([=](const Data::Message &message) {
		updateMessage(message);
	}, lifetime());

	service->messageRemoved(
	) | rpl::filter([=](const Data::MessageRemoved &removed) {
		return (removed.conversationId == _conversationId);
	}) | rpl::on_next([=](const Data::MessageRemoved &removed) {
		removeMessage(removed.messageId);
	}, lifetime());

	service->eventsHandled(
	) | rpl::on_next([=] {
		applyPendingLayout();
	}, lifetime());

	const auto audio = &_session->audio();
	audio->updates(
	) | rpl::on_next([=] {
		repaintAudio();
	}, lifetime());

	audio->finished(
	) | rpl::filter([=](const ::Media::AudioPlayer::State &state) {
		return (state.conversationId == _conversationId);
	}) | rpl::on_next([=](const ::Media::AudioPlayer::State &state) {
		playNextVoice(state.messageId);
	}, lifetime());

	if (const auto conversation = _session->conversation(_conversationId)) {
		_reachable = conversation->reachable();
	}
	_session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return (conversation.id == _conversationId);
	}) | rpl::on_next([=](const Data::Conversation &conversation) {
		setReachable(conversation.reachable());
	}, lifetime());

	// Names of group members arrive as their profiles are fetched.
	_session->conversationUpdated(
	) | rpl::filter([=](const Data::Conversation &conversation) {
		return isGroup() && !conversation.group;
	}) | rpl::on_next([=] {
		relayoutFrom(0, false);
	}, lifetime());

	QObject::connect(
		qGuiApp,
		&QGuiApplication::focusWindowChanged,
		this,
		[=] { refreshGifs(); });

	request({ .type = Data::MessagesPage::Type::Opening });
}

bool ListWidget::isGroup() const {
	const auto conversation = _session->conversation(_conversationId);
	return conversation && conversation->group;
}

bool ListWidget::canWrite() const {
	const auto conversation = _session->conversation(_conversationId);
	return !conversation || conversation->canWrite();
}

void ListWidget::setReachable(bool reachable) {
	if (_reachable == reachable) {
		return;
	}
	_reachable = reachable;
	for (auto &element : _elements) {
		if (element.poll) {
			element.poll->canVote = _reachable && !element.data.poll->ended;
		}
	}
	relayoutFrom(0, false);
}

rpl::producer<int> ListWidget::scrollRequests() const {
	return _scrollRequests.events();
}

rpl::producer<> ListWidget::viewChanges() const {
	return _viewChanges.events();
}

bool ListWidget::empty() const {
	return _haveOldest && _haveNewest && _elements.empty();
}

rpl::producer<Data::MediaGallery> ListWidget::mediaOpenRequests() const {
	return _mediaOpenRequests.events();
}

rpl::producer<Data::Message> ListWidget::editRequests() const {
	return _editRequests.events();
}

rpl::producer<Data::Message> ListWidget::deleteRequests() const {
	return _deleteRequests.events();
}

rpl::producer<Data::Message> ListWidget::replyRequests() const {
	return _replyRequests.events();
}

rpl::producer<QString> ListWidget::profileRequests() const {
	return _profileRequests.events();
}

rpl::producer<Data::Message> ListWidget::forwardRequests() const {
	return _forwardRequests.events();
}

rpl::producer<bool> ListWidget::callRequests() const {
	return _callRequests.events();
}

rpl::producer<Data::Message> ListWidget::pollVotesRequests() const {
	return _pollVotesRequests.events();
}

rpl::producer<Data::Message> ListWidget::contactRequests() const {
	return _contactRequests.events();
}

rpl::producer<Data::Message> ListWidget::contactChatRequests() const {
	return _contactChatRequests.events();
}

rpl::producer<Data::Message> ListWidget::viewOnceRequests() const {
	return _viewOnceRequests.events();
}

rpl::producer<Data::Message> ListWidget::pinRequests() const {
	return _pinRequests.events();
}

rpl::producer<Data::Message> ListWidget::unpinRequests() const {
	return _unpinRequests.events();
}

void ListWidget::setPinned(base::flat_set<int64> ids) {
	_pinned = std::move(ids);
}

rpl::producer<Data::Message> ListWidget::editHistoryRequests() const {
	return _editHistoryRequests.events();
}

void ListWidget::jumpTo(int64 messageId) {
	if (!messageId) {
		return;
	}
	const auto index = indexOf(messageId);
	if (index < 0) {
		request({
			.type = Data::MessagesPage::Type::Around,
			.id = messageId,
		});
		_jumpTarget = messageId;
		return;
	} else if (_loading && Replaces(*_loading)) {
		// Not to where we were going before.
		_loading = std::nullopt;
		_jumpTarget = 0;
	}
	_scrollRequests.fire(showJumpTarget(index));
}

int ListWidget::showJumpTarget(int index) {
	_highlighted = _elements[index].data.id;
	_highlight.stop();
	_highlight.start([=] { update(); }, 1., 0., kHighlightDuration);
	// Some of the messages before it stay in view, like in Telegram.
	return _elements[index].top - (_visibleBottom - _visibleTop) / 3;
}

bool ListWidget::canJumpDown() const {
	if (_elements.empty()) {
		return false;
	} else if (!_haveNewest
		|| (height() - _visibleBottom > st::historyToDownShownAfter)) {
		return true;
	}
	const auto conversation = _session->conversation(_conversationId);
	return conversation
		&& (conversation->unread > 0)
		&& (_newestSeen < _elements.back().data.id);
}

// Like Signal-Desktop's scroll down button.
void ListWidget::jumpDown() {
	using Type = Data::MessagesPage::Type;
	if (_unreadFrom > _newestSeen) {
		const auto index = indexFrom(_unreadFrom);
		if (index < int(_elements.size())) {
			const auto top = _elements[index].top;
			if (top > (_visibleTop + _visibleBottom) / 2) {
				_scrollRequests.fire(top - _topSkip);
				return;
			}
		} else if (!_haveNewest) {
			request({ .type = Type::Around, .id = _unreadFrom });
			return;
		}
	}
	if (_haveNewest) {
		_scrollRequests.fire_copy(kToEnd);
	} else {
		request({ .type = Type::Newest });
	}
}

int64 ListWidget::readSeen() {
	_readTill = std::max(_readTill, _newestSeen);
	return _newestSeen;
}

bool ListWidget::canEdit(const Data::Message &message) const {
	using Status = Data::MessageStatus;
	const auto sent = (message.status == Status::Sent)
		|| (message.status == Status::Delivered)
		|| (message.status == Status::Read);
	const auto age = QDateTime::currentMSecsSinceEpoch() - int64(message.sentAt);
	const auto voice = ranges::any_of(
		message.attachments,
		[](const Data::Attachment &attachment) {
			return attachment.kind == Data::AttachmentKind::Voice;
		});
	return message.outgoing
		&& sent
		&& canWrite()
		&& !message.service
		&& !message.deleted
		&& !message.unsupported
		&& !message.poll
		&& !message.contact
		&& !message.viewOnce
		&& !message.body.isEmpty()
		&& !voice
		&& (age <= kEditMaxAge || _session->isSelf(_conversationId));
}

std::optional<Data::Message> ListWidget::lastEditable() const {
	if (!_haveNewest) {
		return std::nullopt;
	}
	for (auto i = _elements.rbegin(); i != _elements.rend(); ++i) {
		if (i->data.outgoing && !i->data.service) {
			return canEdit(i->data)
				? std::make_optional(i->data)
				: std::nullopt;
		}
	}
	return std::nullopt;
}

auto ListWidget::makeElement(const Data::Message &message) const -> Element {
	auto result = Element{
		.data = message,
		.text = Ui::Text::String(st::msgMinWidth),
		.time = Ui::FormatTime(message.sentAt),
	};
	if (message.service) {
		result.text.setText(st::msgServiceTextStyle, message.body);
		return result;
	} else if (const auto &call = message.call) {
		result.callStatus = (call->duration > 0)
			? (result.time
				+ u", "_q
				+ Ui::FormatCallDuration(int(call->duration / 1000)))
			: result.time;
		return result;
	} else if (message.viewOnce && !message.deleted) {
		result.viewOnce = true;
		return result;
	}
	for (const auto &attachment : message.attachments) {
		result.media.push_back({ .data = attachment });
	}
	result.sticker = (message.attachments.size() == 1)
		&& (message.attachments.front().kind == Data::AttachmentKind::Sticker)
		&& message.body.isEmpty()
		&& !message.quote
		&& message.reactions.empty();
	if (message.deleted) {
		result.text.setMarkedText(
			st::msgTextStyle,
			Ui::Text::Italic(message.deletedBy.isEmpty()
				? u"This message was deleted."_q
				: _session->isSelf(message.deletedBy)
				? u"You deleted this message."_q
				// Signal-Desktop's message--deletedByAdmin.
				: u"Admin %1 deleted this message."_q.arg(
					_session->name(message.deletedBy))));
	} else if (const auto &poll = message.poll) {
		auto view = PollView{
			.question = Ui::Text::String(st::msgMinWidth),
		};
		view.question.setText(st::semiboldTextStyle, poll->question);
		view.canVote = _reachable && !poll->ended;
		for (const auto &option : poll->options) {
			auto row = PollOption{ .text = Ui::Text::String(st::msgMinWidth) };
			row.text.setText(st::msgTextStyle, option);
			view.options.push_back(std::move(row));
		}
		for (const auto &vote : poll->votes) {
			++view.voters;
			const auto ours = _session->isSelf(vote.voter);
			for (const auto index : vote.options) {
				if (index >= 0 && index < int(view.options.size())) {
					++view.options[index].votes;
					view.options[index].chosen |= ours;
				}
			}
		}
		result.poll = std::move(view);
	} else if (const auto &contact = message.contact) {
		auto view = ContactView{
			.name = Ui::Text::String(st::msgMinWidth),
			.details = (!contact->numbers.empty()
				? contact->numbers.front().value
				: !contact->emails.empty()
				? contact->emails.front().value
				: contact->organization),
		};
		view.name.setText(st::semiboldTextStyle, contact->name);
		result.contact = std::move(view);
	} else {
		auto text = Data::RichText(_session, Data::MessageText(message));
		const auto limit = _textLimits.find(message.id);
		auto folded = ReadMoreSlice(
			text,
			(limit != end(_textLimits)) ? limit->second : kReadMoreInitial);
		result.text.setMarkedText(
			st::msgTextStyle,
			folded ? std::move(*folded) : std::move(text),
			kMarkupTextOptions,
			{ .repaint = _repaint });
		if (result.text.hasSpoilers()) {
			// Spoilers only take clicks with a filter; `activate` reveals.
			result.text.setSpoilerLinkFilter([](const ClickContext &) {
				return true;
			});
		}
	}
	if (message.edited) {
		result.time = u"edited "_q + result.time;
	}
	if (const auto &preview = message.linkPreview; preview && !message.deleted) {
		auto made = Preview{
			.title = Ui::Text::String(st::msgMinWidth),
			.description = Ui::Text::String(st::msgMinWidth),
			.link = std::make_shared<UrlClickHandler>(preview->url, false),
			.large = preview->image && LargePreviewPhoto(*preview->image),
		};
		made.title.setText(st::semiboldTextStyle, preview->title);
		made.description.setText(st::defaultTextStyle, preview->description);
		result.preview = std::move(made);
	}
	// With reactions the time goes next to them instead, and with a link
	// preview, poll or contact under it.
	if (message.reactions.empty()
		&& !result.preview
		&& !result.poll
		&& !result.contact) {
		auto skip = st::msgDateSpace + st::msgDateFont->width(result.time);
		if (message.outgoing) {
			skip += StatusWidth();
		}
		result.text.updateSkipBlock(skip, st::msgDateFont->height);
	}
	return result;
}

int ListWidget::indexFrom(int64 id) const {
	const auto i = ranges::lower_bound(
		_elements,
		id,
		ranges::less(),
		[](const Element &e) { return e.data.id; });
	return int(i - begin(_elements));
}

int ListWidget::indexOf(int64 id) const {
	const auto index = indexFrom(id);
	return (index < int(_elements.size()) && _elements[index].data.id == id)
		? index
		: -1;
}

void ListWidget::request(Data::MessagesPage page) {
	_loading = page;
	if (Replaces(page)) {
		_jumpTarget = 0;
	}
	_session->service()->loadMessages(_conversationId, page, kPageSize);
}

void ListWidget::loadMore() {
	using Type = Data::MessagesPage::Type;
	if (_loading) {
		return;
	} else if (_elements.empty()) {
		if (!_haveOldest || !_haveNewest) {
			request({ .type = Type::Newest });
		}
	} else if (!_haveOldest && _visibleTop < st::historyLoadMoreThreshold) {
		request({ .type = Type::Before, .id = _elements.front().data.id });
	} else if (!_haveNewest
		&& height() - _visibleBottom < st::historyLoadMoreThreshold) {
		request({ .type = Type::After, .id = _elements.back().data.id });
	}
}

void ListWidget::applySlice(Data::MessagesSlice &&slice) {
	using Type = Data::MessagesPage::Type;
	if (_loading != slice.page) {
		return;
	}
	_loading = std::nullopt;
	auto added = std::vector<Element>();
	added.reserve(slice.messages.size());
	for (const auto &message : slice.messages) {
		added.push_back(makeElement(message));
	}
	if (Replaces(slice.page)) {
		_haveOldest = !slice.older;
		_haveNewest = !slice.newer;
		_unreadFrom = slice.unread;
		_elements = std::move(added);
		_over = _pressed = Hit();
		refreshGrouping();
		const auto newHeight = layout(width());
		updateSize({ width(), newHeight }, openingTop(slice));
		return;
	}
	const auto before = (slice.page.type == Type::Before);
	const auto index = before ? 0 : int(_elements.size());
	if (before) {
		_haveOldest = !slice.older;
		_over = _pressed = Hit();
	} else {
		_haveNewest = !slice.newer;
	}
	_elements.insert(
		begin(_elements) + index,
		std::make_move_iterator(begin(added)),
		std::make_move_iterator(end(added)));
	relayoutFrom(index, true);
}

int ListWidget::openingTop(const Data::MessagesSlice &slice) {
	using Type = Data::MessagesPage::Type;
	const auto count = int(_elements.size());
	if (!count || slice.page.type == Type::Newest) {
		return kToEnd;
	} else if (const auto target = base::take(_jumpTarget)) {
		// It may be gone since: then where it was.
		return showJumpTarget(std::min(indexFrom(target), count - 1));
	}
	const auto from = _unreadFrom ? _unreadFrom : slice.page.id;
	if (const auto index = indexFrom(from); from && index < count) {
		return _elements[index].top - _topSkip;
	}
	// A message request shows from its start, like in Signal-Desktop.
	const auto conversation = _session->conversation(_conversationId);
	return (conversation && !conversation->accepted && !conversation->blocked)
		? 0
		: kToEnd;
}

void ListWidget::addMessage(const Data::Message &message) {
	const auto count = int(_elements.size());
	const auto index = indexFrom(message.id);
	if (index < count && _elements[index].data.id == message.id) {
		updateMessage(message);
		return;
	}
	const auto written = message.outgoing
		&& !message.service
		&& (message.status == Data::MessageStatus::Sending);
	if (written) {
		// Like Signal-Desktop's isJustSent, it's what to see now, and
		// what was new isn't anymore.
		setUnreadFrom(0);
		if (!_haveNewest) {
			request({ .type = Data::MessagesPage::Type::Newest });
			return;
		}
		_view.newest = true;
	} else if ((index == count) ? !_haveNewest : (!index && !_haveOldest)) {
		// It comes with what's between once that's loaded.
		return;
	} else if (message.unread) {
		refreshUnreadBar(message.id, index);
	}
	if (index < count) {
		_over = _pressed = Hit();
	}
	_elements.insert(begin(_elements) + index, makeElement(message));
	relayoutFrom(index, true);
}

// Over the first message that came while nobody saw the end of the chat,
// like Signal-Desktop's oldestUnseen, and once that was read with all
// after it, over the next such message.
void ListWidget::refreshUnreadBar(int64 id, int index) {
	if (index < int(_elements.size())) {
		if (id > _readTill && id < _unreadFrom) {
			setUnreadFrom(id);
		}
		return;
	}
	const auto waiting = _unreadFrom
		&& (index > 0)
		&& (_elements[index - 1].data.id > _readTill);
	const auto seen = _view.newest && active();
	if (!waiting && !seen) {
		setUnreadFrom(id);
	}
}

void ListWidget::setUnreadFrom(int64 id) {
	const auto was = std::exchange(_unreadFrom, id);
	if (was && was != id) {
		relayoutFrom(indexFrom(was), true);
	}
}

bool ListWidget::active() const {
	return isVisible() && window()->isActiveWindow();
}

void ListWidget::updateMessage(const Data::Message &message) {
	const auto index = indexOf(message.id);
	if (index < 0) {
		return;
	}
	auto &element = _elements[index];
	const auto unreadBar = element.unreadBar;
	const auto attachedTop = element.attachedTop;
	const auto attachedBottom = element.attachedBottom;
	const auto dayTitle = element.dayTitle;
	const auto showName = element.showName;
	const auto showUserpic = element.showUserpic;
	element = makeElement(message);
	element.unreadBar = unreadBar;
	element.attachedTop = attachedTop;
	element.attachedBottom = attachedBottom;
	element.dayTitle = dayTitle;
	element.showName = showName;
	element.showUserpic = showUserpic;
	relayoutFrom(index, false);
}

void ListWidget::removeMessage(int64 id) {
	const auto index = indexOf(id);
	if (index < 0) {
		return;
	}
	_elements.erase(begin(_elements) + index);
	_over = _pressed = Hit();
	relayoutFrom(index, true);
}

void ListWidget::refreshGrouping(int from) {
	const auto group = isGroup();
	const auto count = int(_elements.size());
	const auto newFrom = [&](const Element *previous, const Element &element) {
		return _unreadFrom
			&& (element.data.id >= _unreadFrom)
			&& (previous
				? (previous->data.id < _unreadFrom)
				: (_haveOldest || element.data.id == _unreadFrom));
	};
	for (auto i = from; i < count; ++i) {
		auto &element = _elements[i];
		const auto previous = (i > 0) ? &_elements[i - 1] : nullptr;
		const auto next = (i + 1 < count) ? &_elements[i + 1] : nullptr;
		element.unreadBar = newFrom(previous, element);
		element.attachedTop = previous
			&& !element.unreadBar
			&& Attached(previous->data, element.data);
		element.attachedBottom = next
			&& !newFrom(&element, *next)
			&& Attached(element.data, next->data);
		const auto newDay = !previous
			|| (Ui::TimestampDate(previous->data.sentAt)
				!= Ui::TimestampDate(element.data.sentAt));
		element.dayTitle = newDay
			? Ui::FormatDayTitle(element.data.sentAt)
			: QString();
		const auto fromOthers = group
			&& !element.data.service
			&& !element.data.outgoing;
		element.showName = fromOthers && !element.attachedTop;
		element.showUserpic = fromOthers && !element.attachedBottom;
	}
}

void ListWidget::relayoutFrom(int index, bool regroup) {
	const auto mark = [&](int &from) {
		from = (from < 0) ? index : std::min(from, index);
	};
	if (regroup) {
		mark(_regroupFrom);
	}
	mark(_relayoutFrom);
	if (!_session->service()->handlingEvents()) {
		applyPendingLayout();
	}
}

void ListWidget::applyPendingLayout() {
	const auto count = int(_elements.size());
	// Whether a message is attached to the one before it changes both.
	if (const auto from = std::exchange(_regroupFrom, -1); from >= 0) {
		refreshGrouping(std::clamp(from - 1, 0, count));
	}
	const auto from = std::exchange(_relayoutFrom, -1);
	if (from < 0) {
		return;
	}
	updateSize({ width(), layout(width(), std::clamp(from - 1, 0, count)) });
}

void ListWidget::updateSize(QSize size, std::optional<int> top) {
	_resizing = true;
	resize(size);
	_scrollRequests.fire(top ? *top : viewTop());
	_resizing = false;
	viewUpdated();
	updateLoadingAnimation();
	update();
}

int ListWidget::viewTop() const {
	const auto count = int(_elements.size());
	if (_view.newest) {
		// While nobody looks, only until the first new message is at the
		// top, like in Telegram.
		const auto unread = (_unreadFrom > _readTill && !active())
			? indexFrom(_unreadFrom)
			: count;
		return (unread < count)
			? std::max(_elements[unread].top - _topSkip, _view.top)
			: kToEnd;
	} else if (!_view.id) {
		return _view.top;
	}
	const auto index = indexFrom(_view.id);
	return (index < count)
		? (_elements[index].bubble.y() - _view.shift - _topSkip)
		: kToEnd;
}

void ListWidget::viewUpdated() {
	const auto top = _visibleTop + _topSkip;
	const auto first = ranges::upper_bound(
		_elements,
		top,
		ranges::less(),
		&Element::bottom);
	_view = {
		.newest = _haveNewest
			&& (height() - _visibleBottom <= st::historyAtBottomThreshold),
		.top = _visibleTop,
	};
	if (first != end(_elements)) {
		_view.id = first->data.id;
		_view.shift = first->bubble.y() - top;
	}
	const auto unseen = ranges::upper_bound(
		_elements,
		_visibleBottom - _bottomSkip,
		ranges::less(),
		[](const Element &e) { return e.bubble.y() + e.bubble.height(); });
	_newestSeen = (unseen != begin(_elements))
		? (unseen - 1)->data.id
		: 0;
	loadMore();
	refreshGifs();
	_viewChanges.fire({});
}

void ListWidget::setViewport(const Viewport &viewport) {
	const auto relayout = (width() != viewport.width)
		|| (_topSkip != viewport.topSkip)
		|| (_bottomSkip != viewport.bottomSkip);
	if (!relayout && _visibleBottom == _visibleTop + viewport.height) {
		return;
	}
	applyPendingLayout();
	_topSkip = viewport.topSkip;
	_bottomSkip = viewport.bottomSkip;
	_visibleBottom = _visibleTop + viewport.height;
	updateSize({
		viewport.width,
		relayout ? layout(viewport.width) : height(),
	});
}

int ListWidget::layout(int width, int from) {
	auto top = (from > 0)
		? _elements[from - 1].bottom
		: (st::historyPadding.top() + _topSkip);
	for (auto i = from, count = int(_elements.size()); i < count; ++i) {
		layoutElement(_elements[i], width, top);
		top = _elements[i].bottom;
	}
	return top + st::historyPadding.bottom() + _bottomSkip;
}

void ListWidget::layoutElement(Element &element, int width, int top) const {
	element.top = top;
	if (element.unreadBar) {
		top += DayHeight();
	}
	if (!element.dayTitle.isEmpty()) {
		top += DayHeight();
	}
	if (element.data.service) {
		const auto &serviceMargin = st::msgServiceMargin;
		const auto &servicePadding = st::msgServicePadding;
		const auto textWidth = std::min(
			element.text.maxWidth(),
			std::max(
				std::min(st::msgMaxWidth, width)
					- serviceMargin.left()
					- serviceMargin.right()
					- servicePadding.left()
					- servicePadding.right(),
				1));
		const auto pillWidth = textWidth
			+ servicePadding.left()
			+ servicePadding.right();
		const auto pillHeight = element.text.countHeight(textWidth)
			+ servicePadding.top()
			+ servicePadding.bottom();
		top += serviceMargin.top();
		element.bubble = QRect(
			(width - pillWidth) / 2,
			top,
			pillWidth,
			pillHeight);
		element.bottom = top + pillHeight + serviceMargin.bottom();
		return;
	}

	const auto &margin = st::msgMargin;
	const auto &padding = st::msgPadding;
	const auto inLeft = margin.left() + (isGroup() ? st::msgPhotoSkip : 0);
	const auto available = std::max(
		width - inLeft - margin.right(),
		padding.left() + padding.right() + 1);
	const auto bubbleMax = std::min(st::msgMaxWidth, available);
	const auto textMax = bubbleMax - padding.left() - padding.right();
	top += element.attachedTop ? st::msgMarginAttached : margin.top();

	if (element.data.call) {
		const auto bubbleWidth = std::min(st::historyCallWidth, bubbleMax);
		const auto left = element.data.outgoing
			? (width - margin.left() - bubbleWidth)
			: inLeft;
		element.bubble = QRect(
			left,
			top,
			bubbleWidth,
			st::historyCallHeight);
		top += st::historyCallHeight;
		if (!element.attachedBottom) {
			top += margin.bottom();
		}
		element.bottom = top;
		return;
	}

	const auto hasText = !element.text.isEmpty();
	const auto showName = element.showName && !element.sticker;
	auto bubbleWidth = 0;
	if (hasText || element.media.empty()) {
		bubbleWidth = std::min(element.text.maxWidth(), textMax)
			+ padding.left()
			+ padding.right();
	}
	if (showName) {
		const auto nameWidth = st::msgNameFont->width(
			_session->name(element.data.author));
		bubbleWidth = std::max(
			bubbleWidth,
			std::min(nameWidth, textMax) + padding.left() + padding.right());
	}
	auto hasVisual = false;
	const auto album = (AlbumCount(element.data.attachments) > 1);
	if (album) {
		hasVisual = true;
		bubbleWidth = std::max(
			bubbleWidth,
			std::min(st::maxMediaSize, bubbleMax));
	}
	for (const auto &media : element.media) {
		if (album && IsAlbumTile(media.data)) {
			continue;
		} else if (media.data.shownInline()) {
			hasVisual = true;
			bubbleWidth = std::max(
				bubbleWidth,
				VisualSize(media.data, bubbleMax).width());
		} else {
			bubbleWidth = std::max(
				bubbleWidth,
				std::min(st::msgFileMinWidth, bubbleMax));
		}
	}
	if (hasVisual && hasText) {
		bubbleWidth = std::max(
			bubbleWidth,
			std::min(st::historyPhotoBubbleMinWidth, bubbleMax));
	}
	const auto &reactions = element.data.reactions;
	const auto dateOverlay = !hasText
		&& !element.media.empty()
		&& element.media.back().data.shownInline();
	const auto dateWidth = st::msgDateFont->width(element.time)
		+ (element.data.outgoing ? StatusWidth() : 0);
	if (!reactions.empty()) {
		auto natural = dateOverlay ? 0 : (st::msgDateSpace + dateWidth);
		for (const auto &reaction : reactions) {
			natural += ReactionWidth(reaction) + st::historyReactionSkip;
		}
		bubbleWidth = std::max(
			bubbleWidth,
			std::min(natural, textMax) + padding.left() + padding.right());
	}
	const auto &quote = element.data.quote;
	if (quote) {
		const auto &quotePadding = st::historyQuotePadding;
		const auto thumbnail = quote->thumbnail.isEmpty()
			? 0
			: (st::historyQuoteThumbSize + st::historyQuoteThumbSkip);
		const auto natural = quotePadding.left()
			+ thumbnail
			+ std::max(
				st::msgNameFont->width(_session->name(quote->author)),
				st::normalFont->width(QuoteText(*quote)))
			+ quotePadding.right();
		bubbleWidth = std::max(
			bubbleWidth,
			std::min(natural, textMax) + padding.left() + padding.right());
	}

	if (const auto &preview = element.preview) {
		const auto natural = PreviewNaturalWidth(
			*preview,
			*element.data.linkPreview);
		bubbleWidth = std::max(
			bubbleWidth,
			std::min(natural + padding.left() + padding.right(), bubbleMax));
	}
	if (element.poll) {
		bubbleWidth = std::max(
			bubbleWidth,
			std::min(
				st::historyPollWidth + padding.left() + padding.right(),
				bubbleMax));
	}
	if (element.viewOnce) {
		bubbleWidth = std::max(
			bubbleWidth,
			std::min(st::msgFileMinWidth, bubbleMax));
	}
	if (const auto &contact = element.contact) {
		const auto natural = std::max(
			st::historyContactMinWidth,
			st::historyContactPhotoSize
				+ st::historyContactPhotoSkip
				+ std::max(
					contact->name.maxWidth(),
					st::normalFont->width(contact->details)));
		bubbleWidth = std::max(
			bubbleWidth,
			std::min(natural + padding.left() + padding.right(), bubbleMax));
	}

	auto y = 0;
	if (showName) {
		y += padding.top() + st::msgNameFont->height;
	}
	if (quote) {
		element.quoteRect = QRect(
			padding.left(),
			showName ? (y + st::historyQuoteSkip) : padding.top(),
			0,
			QuoteHeight());
		y = element.quoteRect.y() + element.quoteRect.height();
	} else {
		element.quoteRect = QRect();
	}
	if ((!element.media.empty() || element.viewOnce) && (showName || quote)) {
		y += st::msgMediaNameSkip;
	}
	if (element.viewOnce) {
		element.viewOnceRect = QRect(0, y, bubbleWidth, FileHeight());
		y += FileHeight();
	}
	auto first = true;
	auto albumDone = false;
	element.albumMore = 0;
	for (auto &media : element.media) {
		if (album && IsAlbumTile(media.data)) {
			if (albumDone) {
				continue;
			}
			// Telegram's album layout, all tiles at once.
			albumDone = true;
			if (!first) {
				y += st::msgMediaSkip;
			}
			first = false;
			auto tiles = std::vector<not_null<Media*>>();
			for (auto &tile : element.media) {
				if (IsAlbumTile(tile.data)) {
					if (int(tiles.size()) < kAlbumMaxTiles) {
						tiles.push_back(&tile);
					} else {
						tile.rect = QRect();
						++element.albumMore;
					}
				}
			}
			auto sizes = ranges::views::all(
				tiles
			) | ranges::views::transform([](not_null<Media*> tile) {
				const auto size = tile->data.dimensions;
				return size.isEmpty() ? QSize(1, 1) : size;
			}) | ranges::to_vector;
			const auto layout = Ui::LayoutMediaGroup(
				sizes,
				bubbleWidth,
				st::historyAlbumMinWidth,
				st::historyAlbumSkip);
			auto bottom = 0;
			for (auto i = 0, count = int(tiles.size()); i != count; ++i) {
				tiles[i]->rect = layout[i].geometry.translated(0, y);
				bottom = std::max(bottom, layout[i].geometry.bottom() + 1);
			}
			y += bottom;
			continue;
		}
		if (!first && media.data.shownInline()) {
			y += st::msgMediaSkip;
		}
		first = false;
		if (media.data.shownInline()) {
			const auto size = VisualSize(media.data, bubbleWidth);
			const auto height = element.sticker
				? size.height()
				: std::clamp(
					(bubbleWidth * size.height()) / std::max(size.width(), 1),
					st::minPhotoSize,
					st::maxMediaSize);
			media.rect = element.sticker
				? QRect(0, y, size.width(), size.height())
				: QRect(0, y, bubbleWidth, height);
			bubbleWidth = std::max(bubbleWidth, media.rect.width());
		} else {
			media.rect = QRect(0, y, bubbleWidth, FileHeight());
		}
		y += media.rect.height();
	}
	if (quote) {
		element.quoteRect.setWidth(
			bubbleWidth - padding.left() - padding.right());
	}
	if (hasText) {
		const auto textWidth = bubbleWidth - padding.left() - padding.right();
		element.textTop = element.media.empty()
			? (quote
				? (y + st::historyQuoteSkip)
				: showName
				? y
				: padding.top())
			: (y + padding.top());
		y = element.textTop
			+ element.text.countHeight(textWidth)
			+ padding.bottom();
	} else if (auto &poll = element.poll) {
		const auto inner = bubbleWidth - padding.left() - padding.right();
		const auto top = showName ? (y + st::msgMediaNameSkip) : padding.top();
		const auto height = layoutPoll(*poll, inner);
		const auto shift = QPoint(padding.left(), top);
		poll->rect = QRect(shift, QSize(inner, height));
		for (auto &option : poll->options) {
			option.rect.translate(shift);
		}
		poll->footer.translate(shift);
		element.textTop = top;
		y = top + height + padding.bottom();
		if (reactions.empty()) {
			// The time gets a line of its own under the poll.
			y += st::msgDateFont->height;
		}
	} else if (element.viewOnce) {
		element.textTop = 0;
	} else if (auto &contact = element.contact) {
		const auto inner = bubbleWidth - padding.left() - padding.right();
		const auto top = quote
			? (y + st::historyQuoteSkip)
			: showName
			? (y + st::msgMediaNameSkip)
			: padding.top();
		contact->rect = QRect(
			padding.left(),
			top,
			inner,
			st::historyContactPhotoSize);
		auto bottom = contact->rect.y() + contact->rect.height();
		if (!element.data.contact->chat.isEmpty()) {
			contact->button = QRect(
				padding.left(),
				bottom + st::historyContactButtonTop,
				inner,
				st::historyContactButtonHeight);
			bottom = contact->button.y() + contact->button.height();
		} else {
			contact->button = QRect();
		}
		element.textTop = top;
		y = bottom + padding.bottom();
		if (reactions.empty()) {
			// The time gets a line of its own under the card.
			y += st::msgDateFont->height;
		}
	} else if (element.media.empty()) {
		element.textTop = padding.top();
		y = padding.top() + st::msgDateFont->height + padding.bottom();
	} else {
		element.textTop = 0;
	}
	if (auto &preview = element.preview) {
		const auto inner = bubbleWidth - padding.left() - padding.right();
		const auto top = hasText
			? (y - padding.bottom() + st::historyPageSkip)
			: (y + padding.top());
		const auto height = layoutPreview(
			*preview,
			*element.data.linkPreview,
			inner);
		preview->rect = QRect(padding.left(), top, inner, height);
		y = top + height + padding.bottom();
		if (reactions.empty()) {
			// The time gets a line of its own under the preview.
			y += st::msgDateFont->height;
		}
	}

	element.reactionRects.clear();
	if (!reactions.empty()) {
		// Pills flow in rows under the text or media; the time takes the
		// end of the last row, or a line of its own.
		const auto inner = bubbleWidth - padding.left() - padding.right();
		const auto height = ReactionHeight();
		auto top = hasText
			? (y - padding.bottom() + st::historyReactionsTop)
			: dateOverlay
			? (y + padding.top())
			: y;
		auto x = 0;
		for (const auto &reaction : reactions) {
			const auto width = ReactionWidth(reaction);
			if (x > 0 && x + width > inner) {
				x = 0;
				top += height + st::historyReactionSkip;
			}
			element.reactionRects.push_back(
				QRect(padding.left() + x, top, width, height));
			x += width + st::historyReactionSkip;
		}
		y = top + height + padding.bottom();
		const auto dateFits = (x - st::historyReactionSkip
			+ st::msgDateSpace
			+ dateWidth) <= inner;
		if (!dateOverlay && !dateFits) {
			y += st::msgDateFont->height;
		}
	}

	const auto left = element.data.outgoing
		? (width - margin.left() - bubbleWidth)
		: inLeft;
	element.bubble = QRect(left, top, bubbleWidth, y);
	top += y;
	if (!element.attachedBottom) {
		top += margin.bottom();
	}
	element.bottom = top;
}

void ListWidget::setVisibleTopBottom(int top, int bottom) {
	const auto moved = (_visibleTop != top) || (_visibleBottom != bottom);
	_visibleTop = top;
	_visibleBottom = bottom;
	// Themed bubbles take their color from where they are in view.
	if (moved && _bubbleColors) {
		update();
	}
	if (moved && !_resizing && _relayoutFrom < 0) {
		viewUpdated();
	}
}

void ListWidget::refreshGifs() {
	auto wanted = std::vector<std::pair<int64, QString>>();
	for (auto i = _elements.rbegin(); i != _elements.rend(); ++i) {
		if (i->bottom <= _visibleTop) {
			break;
		} else if (i->top >= _visibleBottom) {
			continue;
		}
		for (const auto &media : i->media) {
			const auto &data = media.data;
			if (data.kind == Data::AttachmentKind::Gif
				&& data.state == Data::AttachmentState::Ready
				&& !data.path.isEmpty()
				&& !media.rect.isEmpty()
				&& int(wanted.size()) < kMaxGifs) {
				wanted.emplace_back(data.id, data.path);
			}
		}
	}
	for (auto i = begin(_gifs); i != end(_gifs);) {
		const auto keep = ranges::contains(
			wanted,
			i->first,
			&std::pair<int64, QString>::first);
		i = keep ? (i + 1) : _gifs.erase(i);
	}
	// Like Signal-Desktop, only while the window has the focus.
	const auto paused = !window()->isActiveWindow();
	for (const auto &[id, path] : wanted) {
		if (const auto i = _gifs.find(id); i != end(_gifs)) {
			if (i->second.player) {
				i->second.player->setPaused(paused);
			}
			continue;
		}
		_gifs.emplace(id);
		crl::async([=, weak = base::make_weak(this)] {
			auto data = ::Media::ReadFile(path);
			crl::on_main(weak, [=, data = std::move(data)]() mutable {
				const auto i = _gifs.find(id);
				if (i == end(_gifs) || i->second.player || data.isEmpty()) {
					return;
				}
				i->second.player = std::make_unique<::Media::GifPlayer>(
					std::move(data),
					crl::guard(weak, [=](QImage frame) {
						const auto j = _gifs.find(id);
						if (j != end(_gifs)) {
							j->second.frame = std::move(frame);
							_prepared.remove(id);
							update();
						}
					}));
				i->second.player->setPaused(!window()->isActiveWindow());
			});
		});
	}
}

void ListWidget::setBubbleColors(std::optional<BubbleColors> colors) {
	_bubbleColors = std::move(colors);
	if (_bubbleColors) {
		_linkColor.update(_bubbleColors->link);
		_themedPalette = st::historyTextOutPalette;
		_themedPalette.linkFg = _linkColor.color();
		_themedPalette.monoFg = _linkColor.color();
		_themedPalette.selectLinkFg = _linkColor.color();
	}
	update();
}

void ListWidget::setServiceBg(std::optional<QColor> color) {
	if (_serviceBg != color) {
		_serviceBg = color;
		update();
	}
}

void ListWidget::setBlurredBackground(
		QImage image,
		QWidget *owner,
		float64 scale) {
	_blurred = std::move(image);
	_blurOwner = owner;
	_blurScale = scale;
	update();
}

void ListWidget::paintFrost(
		QPainter &p,
		const QPainterPath &path,
		const QColor &color) const {
	if (_blurred.isNull() || !_blurOwner || color.alpha() == 255) {
		return;
	}
	Window::Theme::PaintFrost(
		p,
		path,
		_blurred,
		mapTo(_blurOwner, QPoint()),
		_blurScale);
}

// The tail is an icon: the frost goes through its shape.
void ListWidget::paintFrost(
		QPainter &p,
		const style::icon &icon,
		QPoint position,
		const QColor &color) const {
	if (_blurred.isNull() || !_blurOwner || color.alpha() == 255) {
		return;
	}
	const auto ratio = style::DevicePixelRatio();
	auto image = QImage(
		icon.size() * ratio,
		QImage::Format_ARGB32_Premultiplied);
	image.setDevicePixelRatio(ratio);
	image.fill(Qt::transparent);
	{
		auto q = QPainter(&image);
		auto shape = QPainterPath();
		shape.addRect(QRectF(QPointF(), QSizeF(icon.size())));
		Window::Theme::PaintFrost(
			q,
			shape,
			_blurred,
			mapTo(_blurOwner, position),
			_blurScale);
		q.setCompositionMode(QPainter::CompositionMode_DestinationIn);
		icon.paint(q, 0, 0, icon.width());
	}
	p.drawImage(position, image);
}

QColor ListWidget::outColor(
		const style::color &fallback,
		QColor BubbleColors::*field) const {
	return _bubbleColors ? (*_bubbleColors).*field : fallback->c;
}

QColor ListWidget::themedBubbleColorAt(int y) const {
	const auto range = std::max(_visibleBottom - _visibleTop, 1);
	const auto progress = std::clamp(
		(y - _visibleTop) / float64(range),
		0.,
		1.);
	return anim::color(_bubbleColors->top, _bubbleColors->bottom, progress);
}

void ListWidget::requestImage(const Data::Attachment &attachment) {
	const auto id = attachment.id;
	// A video shows a picture of its first frame, once we made one.
	const auto path = attachment.video()
		? attachment.thumbnail
		: attachment.path;
	if (path.isEmpty()
		|| _images.contains(id)
		|| _decoding.contains(id)) {
		return;
	}
	_decoding.emplace(id);
	const auto limit = st::maxMediaSize * style::DevicePixelRatio();
	crl::async([=, weak = base::make_weak(this)] {
		auto data = ::Media::ReadFile(path);
		auto buffer = QBuffer(&data);
		auto reader = QImageReader(&buffer);
		reader.setAutoTransform(true);
		const auto original = reader.size();
		if (original.width() > 2 * limit && original.height() > 2 * limit) {
			reader.setScaledSize(original.scaled(
				2 * limit,
				2 * limit,
				Qt::KeepAspectRatioByExpanding));
		}
		auto image = reader.read();
		if (!image.isNull()
			&& image.width() > limit
			&& image.height() > limit) {
			image = image.scaled(
				limit,
				limit,
				Qt::KeepAspectRatioByExpanding,
				Qt::SmoothTransformation);
		}
		crl::on_main(weak, [=, image = std::move(image)]() mutable {
			imageReady(id, std::move(image));
		});
	});
}

void ListWidget::requestThumbnail(const QString &path) {
	if (_thumbnails.contains(path)) {
		return;
	}
	_thumbnails.emplace(path, QImage());
	const auto side = st::historyQuoteThumbSize;
	const auto size = side * style::DevicePixelRatio();
	auto rounded = QPainterPath();
	rounded.addRoundedRect(
		QRectF(0, 0, side, side),
		st::historyQuoteThumbRadius,
		st::historyQuoteThumbRadius);
	crl::async([=, weak = base::make_weak(this)] {
		auto data = ::Media::ReadFile(path);
		auto buffer = QBuffer(&data);
		auto reader = QImageReader(&buffer);
		reader.setAutoTransform(true);
		const auto original = reader.size();
		if (original.isValid()) {
			reader.setScaledSize(original.scaled(
				size,
				size,
				Qt::KeepAspectRatioByExpanding));
		}
		auto image = reader.read();
		if (!image.isNull()) {
			image = PrepareVisual(image, QSize(side, side), &rounded);
		}
		crl::on_main(weak, [=, image = std::move(image)]() mutable {
			_thumbnails[path] = std::move(image);
			update();
		});
	});
}

void ListWidget::imageReady(int64 attachmentId, QImage image) {
	_decoding.remove(attachmentId);
	if (image.isNull()) {
		image = QImage(1, 1, QImage::Format_ARGB32_Premultiplied);
		image.fill(Qt::transparent);
	}
	_images[attachmentId] = std::move(image);
	_prepared.remove(attachmentId);
	update();
}

void ListWidget::updateLoadingAnimation() {
	auto any = false;
	for (const auto &element : _elements) {
		for (const auto &media : element.media) {
			if (media.data.loading()) {
				any = true;
				if (element.bottom > _visibleTop) {
					update(media.rect.translated(element.bubble.topLeft()));
				}
			}
		}
		if (element.viewOnce
			&& !element.data.attachments.empty()
			&& element.data.attachments.front().loading()) {
			any = true;
			if (element.bottom > _visibleTop) {
				update(element.viewOnceRect.translated(
					element.bubble.topLeft()));
			}
		}
	}
	if (any && !_loadingAnimation.animating()) {
		_loadingAnimation.start();
	} else if (!any && _loadingAnimation.animating()) {
		_loadingAnimation.stop();
	}
}

auto ListWidget::hitTest(QPoint point) const -> Hit {
	const auto i = ranges::upper_bound(
		_elements,
		point.y(),
		ranges::less(),
		&Element::bottom);
	if (i == end(_elements) || !i->bubble.contains(point)) {
		return {};
	}
	const auto index = int(i - begin(_elements));
	if (i->data.call) {
		return { .element = index, .call = true };
	} else if (i->data.service && i->data.noticeTarget) {
		return { .element = index, .notice = true };
	}
	const auto local = point - i->bubble.topLeft();
	if (i->data.sendAgain && failedMarkRect(*i).contains(point)) {
		return { .element = index, .sendAgain = true };
	}
	if (i->quoteRect.contains(local)) {
		return { index, -1, true };
	}
	for (auto j = 0, count = int(i->reactionRects.size()); j != count; ++j) {
		if (_reachable && i->reactionRects[j].contains(local)) {
			return { index, -1, false, j };
		}
	}
	for (auto j = 0, count = int(i->media.size()); j != count; ++j) {
		if (i->media[j].rect.contains(local)) {
			return { index, j };
		}
	}
	if (const auto &poll = i->poll) {
		for (auto j = 0, count = int(poll->options.size()); j != count; ++j) {
			if (poll->canVote && poll->options[j].rect.contains(local)) {
				return { .element = index, .pollOption = j };
			}
		}
		if (poll->voters > 0 && poll->footer.contains(local)) {
			return { .element = index, .pollVotes = true };
		}
	}
	if (i->viewOnce && i->viewOnceRect.contains(local)) {
		return { .element = index, .viewOnce = true };
	}
	if (const auto &contact = i->contact) {
		if (contact->button.contains(local)) {
			return { .element = index, .contactMessage = true };
		} else if (contact->rect.contains(local)) {
			return { .element = index, .contact = true };
		}
	}
	if (i->preview && i->preview->rect.contains(local)) {
		return { .element = index, .link = i->preview->link };
	}
	if (!i->data.service && !i->text.isEmpty()) {
		const auto &padding = st::msgPadding;
		const auto state = i->text.getStateLeft(
			local - QPoint(padding.left(), i->textTop),
			i->bubble.width() - padding.left() - padding.right(),
			i->bubble.width());
		if (state.link) {
			return { .element = index, .link = state.link };
		}
	}
	return { index, -1 };
}

// The corner with the time and the mark, wherever it's painted.
QRect ListWidget::failedMarkRect(const Element &element) const {
	const auto &padding = st::msgPadding;
	const auto width = padding.right()
		+ st::msgSendingSize
		+ st::msgDateFont->width(element.time)
		+ padding.right();
	const auto height = st::msgDateFont->height + 2 * padding.bottom();
	const auto &bubble = element.bubble;
	return QRect(
		bubble.x() + bubble.width() - width,
		bubble.y() + bubble.height() - height,
		width,
		height);
}

void ListWidget::activate(const Hit &hit) {
	if (dynamic_cast<Ui::Text::SpoilerClickHandler*>(hit.link.get())) {
		// The handler points at the text where it was made, which moves
		// with the elements, so the reveal goes through the element.
		_elements[hit.element].text.setSpoilerRevealed(
			true,
			anim::type::normal);
		return;
	}
	const auto url = dynamic_cast<UrlClickHandler*>(hit.link.get());
	const auto mention = url
		? Data::MentionFromUrl(url->originalUrl())
		: QString();
	if (url && url->originalUrl() == kReadMoreUrl) {
		readMore(hit.element);
	} else if (!mention.isEmpty()) {
		_profileRequests.fire_copy(mention);
	} else {
		hit.link->onClick({ Qt::LeftButton });
	}
}

void ListWidget::readMore(int index) {
	const auto message = _elements[index].data;
	const auto i = _textLimits.find(message.id);
	_textLimits[message.id] = ((i != end(_textLimits))
		? i->second
		: kReadMoreInitial) + kReadMoreStep;
	// It grows downwards, also when its end was in view.
	_view.newest = false;
	updateMessage(message);
}

auto ListWidget::media(Hit hit) const -> const Media * {
	if (hit.element < 0
		|| hit.element >= int(_elements.size())
		|| hit.media < 0
		|| hit.media >= int(_elements[hit.element].media.size())) {
		return nullptr;
	}
	return &_elements[hit.element].media[hit.media];
}

// The photos and videos of its message ready to show, from it.
Data::MediaGallery ListWidget::albumOf(
		const Data::Attachment &attachment) const {
	auto result = Data::MediaGallery{ .items = { attachment } };
	for (const auto &element : _elements) {
		const auto &list = element.data.attachments;
		if (!ranges::contains(list, attachment.id, &Data::Attachment::id)) {
			continue;
		}
		result.items.clear();
		for (const auto &item : list) {
			if (item.shownInline()
				&& item.state == Data::AttachmentState::Ready
				&& !item.path.isEmpty()) {
				if (item.id == attachment.id) {
					result.index = int(result.items.size());
				}
				result.items.push_back(item);
			}
		}
		break;
	}
	return result;
}

void ListWidget::activate(const Data::Attachment &attachment) {
	using State = Data::AttachmentState;
	switch (attachment.state) {
	case State::Ready:
		if (attachment.shownInline()) {
			_mediaOpenRequests.fire(albumOf(attachment));
		} else if (!attachment.path.isEmpty()) {
			::Media::OpenFile(attachment.path, attachment.fileName);
		}
		break;
	case State::Pending:
	case State::Failed:
		if (!attachment.loading()) {
			_session->service()->downloadAttachment(attachment.id);
		}
		break;
	default:
		break;
	}
}

void ListWidget::saveAs(const Data::Attachment &attachment) {
	const auto info = QFileInfo(attachment.path);
	const auto name = attachment.fileName.isEmpty()
		? (u"shingo_"_q
			+ QDateTime::currentDateTime().toString(u"yyyy-MM-dd_HH-mm-ss"_q)
			+ (info.suffix().isEmpty() ? QString() : ('.' + info.suffix())))
		: attachment.fileName;
	const auto target = QFileDialog::getSaveFileName(
		window(),
		u"Save File"_q,
		QDir(QStandardPaths::writableLocation(
			QStandardPaths::DownloadLocation)).filePath(name));
	if (!target.isEmpty()) {
		::Media::SaveFile(attachment.path, target);
	}
}

void ListWidget::mouseMoveEvent(QMouseEvent *e) {
	const auto over = hitTest(e->pos());
	if (_over != over) {
		_over = over;
		setCursor((media(over)
				|| over.quote
				|| over.reaction >= 0
				|| over.link
				|| over.call
				|| over.pollOption >= 0
				|| over.pollVotes
				|| over.contact
				|| over.contactMessage
				|| over.viewOnce
				|| over.notice
				|| over.sendAgain)
			? style::cur_pointer
			: style::cur_default);
	}
}

void ListWidget::mousePressEvent(QMouseEvent *e) {
	if (e->button() == Qt::LeftButton) {
		_pressed = hitTest(e->pos());
	}
}

void ListWidget::mouseReleaseEvent(QMouseEvent *e) {
	const auto pressed = std::exchange(_pressed, Hit());
	if (e->button() != Qt::LeftButton || pressed != hitTest(e->pos())) {
		return;
	}
	if (pressed.call) {
		// In a group it joins the group's call.
		if (const auto &call = _elements[pressed.element].data.call) {
			_callRequests.fire_copy(call->video);
		}
	} else if (pressed.pollOption >= 0) {
		votePoll(_elements[pressed.element], pressed.pollOption);
	} else if (pressed.pollVotes) {
		_pollVotesRequests.fire_copy(_elements[pressed.element].data);
	} else if (pressed.contact) {
		_contactRequests.fire_copy(_elements[pressed.element].data);
	} else if (pressed.contactMessage) {
		_contactChatRequests.fire_copy(_elements[pressed.element].data);
	} else if (pressed.viewOnce) {
		clickViewOnce(_elements[pressed.element].data);
	} else if (pressed.notice) {
		jumpTo(_elements[pressed.element].data.noticeTarget);
	} else if (pressed.sendAgain) {
		_session->service()->sendAgain(_elements[pressed.element].data.id);
	} else if (pressed.link) {
		activate(pressed);
	} else if (pressed.reaction >= 0) {
		const auto &message = _elements[pressed.element].data;
		toggleReaction(message, message.reactions[pressed.reaction].emoji);
	} else if (pressed.quote) {
		const auto &quote = _elements[pressed.element].data.quote;
		if (quote && quote->messageId) {
			jumpTo(quote->messageId);
		}
	} else if (const auto found = media(pressed)) {
		const auto &element = _elements[pressed.element];
		if (element.data.sendAgain
			&& found->data.state == Data::AttachmentState::Failed) {
			_session->service()->sendAgain(element.data.id);
		} else if (found->data.audio()
			&& found->data.state == Data::AttachmentState::Ready
			&& !found->data.path.isEmpty()) {
			clickAudio(element, *found, e->pos());
		} else {
			activate(found->data);
		}
	}
}

void ListWidget::contextMenuEvent(QContextMenuEvent *e) {
	using Status = Data::MessageStatus;
	const auto hit = hitTest(e->pos());
	if (hit.element < 0 || _elements[hit.element].data.service) {
		return;
	}
	const auto message = _elements[hit.element].data;
	_menu = base::make_unique_q<Ui::PopupMenu>(this, st::popupMenuWithIcons);
	if (message.call) {
		_menu->addAction(u"Delete"_q, [=] {
			_deleteRequests.fire_copy(message);
		}, &st::historyMenuIconDelete);
		_menu->popup(e->globalPos());
		return;
	}
	const auto failed = message.outgoing
		&& (message.status == Status::Failed
			|| message.status == Status::Sending);
	if (message.sendAgain) {
		_menu->addAction(u"Send again"_q, [=] {
			_session->service()->sendAgain(message.id);
		}, &st::historyMenuIconSendAgain);
	}
	const auto writable = canWrite();
	if (!message.deleted && !failed && _reachable) {
		const auto chosen = ranges::find(
			message.reactions,
			true,
			&Data::Reaction::chosen);
		_menu->addAction(CreateReactionsStrip(
			_menu.get(),
			QuickReactions(_session->service()->preferredReactions()),
			(chosen != end(message.reactions)) ? chosen->emoji : QString(),
			[=](const QString &emoji) { toggleReaction(message, emoji); },
			[=](QPoint globalPosition) {
				_reactionPickerRequests.fire({
					.messageId = message.id,
					.globalPosition = globalPosition,
				});
			}));
		_menu->addSeparator(&st::historyMenuSeparator);
		if (writable) {
			_menu->addAction(u"Reply"_q, [=] {
				_replyRequests.fire_copy(message);
			}, &st::historyMenuIconReply);
		}
	}
	if (canEdit(message)) {
		_menu->addAction(u"Edit"_q, [=] {
			_editRequests.fire_copy(message);
		}, &st::historyMenuIconEdit);
	}
	// In a group, those who may edit its details pin; Signal-Desktop's
	// canSenderEditGroupAttributes.
	const auto conversation = _session->conversation(_conversationId);
	const auto canPin = !message.deleted
		&& !failed
		&& _reachable
		&& conversation
		&& (!conversation->group || conversation->canEdit);
	if (canPin && _pinned.contains(message.id)) {
		_menu->addAction(u"Unpin"_q, [=] {
			_unpinRequests.fire_copy(message);
		}, &st::historyMenuIconUnpin);
	} else if (canPin) {
		_menu->addAction(u"Pin"_q, [=] {
			_pinRequests.fire_copy(message);
		}, &st::historyMenuIconPin);
	}
	if (message.edited && !message.deleted) {
		_menu->addAction(u"Edit history"_q, [=] {
			_editHistoryRequests.fire_copy(message);
		}, &st::historyMenuIconEditHistory);
	}
	if (const auto &poll = message.poll) {
		if (!poll->votes.empty()) {
			_menu->addAction(u"View votes"_q, [=] {
				_pollVotesRequests.fire_copy(message);
			}, &st::historyMenuIconPoll);
		}
		if (message.outgoing && !poll->ended && writable) {
			const auto service = _session->service();
			const auto id = message.id;
			_menu->addAction(u"End poll"_q, [=] {
				service->endPoll(id);
			}, &st::historyMenuIconPollEnd);
		}
	}
	if (!message.body.isEmpty() && !message.deleted) {
		_menu->addAction(u"Copy Text"_q, [=] {
			QGuiApplication::clipboard()->setText(Data::PlainText(
				_session,
				Data::MessageText(message),
				false));
		}, &st::historyMenuIconCopy);
	}
	const auto found = media(hit);
	if (found
		&& found->data.state == Data::AttachmentState::Ready
		&& !found->data.path.isEmpty()) {
		const auto attachment = found->data;
		_menu->addAction(u"Open"_q, [=] {
			::Media::OpenFile(attachment.path, attachment.fileName);
		}, attachment.shownInline() ? &st::historyMenuIconPhoto : &st::historyMenuIconFile);
		// No Show in Folder: our copy is encrypted.
		_menu->addAction(u"Save As\u2026"_q, [=] {
			saveAs(attachment);
		}, &st::historyMenuIconSaveAs);
	}
	const auto forwardable = !message.deleted
		&& !message.unsupported
		&& !message.poll
		&& !message.contact
		&& !message.viewOnce
		&& (!message.body.isEmpty() || !message.attachments.empty());
	if (forwardable) {
		_menu->addAction(u"Forward"_q, [=] {
			_forwardRequests.fire_copy(message);
		}, &st::historyMenuIconForward);
	}
	_menu->addAction(u"Delete"_q, [=] {
		_deleteRequests.fire_copy(message);
	}, &st::historyMenuIconDelete);

	const auto sent = (message.status == Status::Sent)
		|| (message.status == Status::Delivered)
		|| (message.status == Status::Read);
	const auto seen = message.outgoing
		&& sent
		&& !message.deleted
		&& !_session->isSelf(_conversationId);
	const auto edited = message.edited && message.editedAt && !message.deleted;
	const auto reactions = isGroup() && !message.reactions.empty();
	if (seen || edited || reactions) {
		_menu->addSeparator(&st::historyMenuSeparator);
	}
	if (reactions) {
		_menu->addAction(CreateReactionsAction(_menu.get(), _session, message));
	}
	if (edited) {
		_menu->addAction(CreateEditedAction(_menu.get(), message.editedAt));
	}
	if (seen) {
		_menu->addAction(isGroup()
			? CreateSeenAction(_menu.get(), _session, message)
			: CreateReadAction(_menu.get(), _session, message));
	}
	_menu->popup(e->globalPos());
}

void ListWidget::leaveEventHook(QEvent *e) {
	_over = Hit();
	setCursor(style::cur_default);
}

void ListWidget::paintEvent(QPaintEvent *e) {
	auto p = Painter(this);
	const auto clip = e->rect();
	const auto from = ranges::upper_bound(
		_elements,
		clip.top(),
		ranges::less(),
		&Element::bottom);
	for (auto i = from; i != end(_elements); ++i) {
		if (i->top > clip.bottom()) {
			break;
		}
		auto top = i->top;
		if (i->unreadBar) {
			paintDay(p, u"Unread messages"_q, top, st::windowActiveTextFg);
			top += DayHeight();
		}
		if (!i->dayTitle.isEmpty()) {
			paintDay(p, i->dayTitle, top, st::msgServiceFg);
		}
		if (i->data.service) {
			paintService(p, *i);
		} else {
			for (const auto &media : i->media) {
				if (media.data.shownInline() && !media.rect.isEmpty()) {
					requestImage(media.data);
				}
				if (::Media::Prober::Wanted(media.data)) {
					_session->prober().request(media.data);
				}
			}
			if (i->data.quote && !i->data.quote->thumbnail.isEmpty()) {
				requestThumbnail(i->data.quote->thumbnail);
			}
			if (const auto &preview = i->data.linkPreview) {
				if (const auto &image = preview->image) {
					requestImage(*image);
				}
			}
			if (const auto &contact = i->data.contact) {
				if (const auto &avatar = contact->avatar) {
					requestImage(*avatar);
				}
			}
			paintElement(p, *i);
		}
	}
}

void ListWidget::paintDay(
		QPainter &p,
		const QString &title,
		int top,
		const style::color &fg) const {
	const auto &margin = st::msgServiceMargin;
	const auto &padding = st::msgServicePadding;
	const auto &font = st::msgServiceFont;
	const auto textWidth = font->width(title);
	const auto pill = QRect(
		(width() - textWidth) / 2 - padding.left(),
		top + margin.top(),
		textWidth + padding.left() + padding.right(),
		padding.top() + font->height + padding.bottom());
	{
		const auto radius = std::min(st::msgServiceRadius, pill.height() / 2);
		const auto color = _serviceBg.value_or(st::msgServiceBg->c);
		auto shape = QPainterPath();
		shape.addRoundedRect(pill, radius, radius);
		PaintServiceShadow(p, shape, color);
		paintFrost(p, shape, color);
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(color);
		p.drawPath(shape);
	}
	p.setFont(font);
	p.setPen(fg);
	// Not in a rectangle: a width rounded down would wrap the title.
	p.drawText(
		pill.x() + padding.left(),
		pill.y() + padding.top() + font->ascent,
		title);
}

void ListWidget::paintService(Painter &p, const Element &element) const {
	const auto pill = element.bubble;
	{
		const auto radius = std::min(
			st::msgServiceRadius,
			st::msgServiceFont->height / 2 + st::msgServicePadding.top());
		const auto color = _serviceBg.value_or(st::msgServiceBg->c);
		auto shape = QPainterPath();
		shape.addRoundedRect(pill, radius, radius);
		PaintServiceShadow(p, shape, color);
		paintFrost(p, shape, color);
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(color);
		p.drawPath(shape);
	}
	const auto &padding = st::msgServicePadding;
	p.setPen(st::msgServiceFg);
	element.text.drawLeft(
		p,
		pill.x() + padding.left(),
		pill.y() + padding.top(),
		pill.width() - padding.left() - padding.right(),
		width(),
		style::al_top);
}

void ListWidget::paintBubble(QPainter &p, const Element &element) const {
	const auto outgoing = element.data.outgoing;
	const auto bubble = element.bubble;
	const auto path = ElementBubblePath(
		bubble,
		outgoing,
		element.attachedTop,
		element.attachedBottom);
	const auto tail = !element.attachedBottom;
	const auto &tailIcon = outgoing
		? st::historyBubbleTailOut
		: st::historyBubbleTailIn;
	const auto &tailShadow = outgoing
		? st::historyBubbleTailOutShadow
		: st::historyBubbleTailInShadow;
	const auto tailLeft = outgoing
		? (bubble.x() + bubble.width())
		: (bubble.x() - tailIcon.width());
	const auto tailTop = bubble.y() + bubble.height() - tailIcon.height();
	const auto themed = outgoing && _bubbleColors;
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(themed
			? _bubbleColors->shadow
			: (outgoing ? st::msgOutShadow : st::msgInShadow)->c);
		p.drawPath(path.translated(0, st::msgShadow));
		if (tail && themed) {
			tailShadow.paint(
				p,
				tailLeft,
				tailTop + st::msgShadow,
				width(),
				_bubbleColors->shadow);
		} else if (tail) {
			tailShadow.paint(p, tailLeft, tailTop + st::msgShadow, width());
		}
		if (themed) {
			auto gradient = QLinearGradient(
				QPointF(0, _visibleTop),
				QPointF(0, std::max(_visibleBottom, _visibleTop + 1)));
			gradient.setColorAt(0., _bubbleColors->top);
			gradient.setColorAt(1., _bubbleColors->bottom);
			p.setBrush(gradient);
		} else {
			const auto &color = outgoing ? st::msgOutBg : st::msgInBg;
			paintFrost(p, path, color->c);
			if (tail) {
				paintFrost(p, tailIcon, QPoint(tailLeft, tailTop), color->c);
			}
			p.setPen(Qt::NoPen);
			p.setBrush(color);
		}
		p.drawPath(path);
	}
	if (tail && themed) {
		tailIcon.paint(
			p,
			tailLeft,
			tailTop,
			width(),
			themedBubbleColorAt(tailTop + tailIcon.height() / 2));
	} else if (tail) {
		tailIcon.paint(p, tailLeft, tailTop, width());
	}
}

void ListWidget::paintHighlight(QPainter &p, const Element &element) const {
	if (element.data.id != _highlighted || !_highlight.animating()) {
		return;
	}
	p.setOpacity(_highlight.value(0.));
	p.fillRect(
		0,
		element.bubble.y() - st::msgMargin.top(),
		width(),
		element.bubble.height() + st::msgMargin.top() + st::msgMargin.bottom(),
		st::msgSelectOverlay);
	p.setOpacity(1.);
}

void ListWidget::paintQuote(QPainter &p, const Element &element) const {
	const auto &quote = *element.data.quote;
	const auto rect = element.quoteRect.translated(element.bubble.topLeft());
	const auto outgoing = element.data.outgoing;
	const auto color = outgoing
		? outColor(st::msgOutReplyBarColor, &BubbleColors::name)
		: Ui::PeerNameColor(quote.author)->c;
	PaintQuoteBox(p, rect, color);

	const auto &padding = st::historyQuotePadding;
	auto left = rect.x() + padding.left();
	if (!quote.thumbnail.isEmpty()) {
		const auto size = st::historyQuoteThumbSize;
		const auto thumb = QRect(
			left,
			rect.y() + (rect.height() - size) / 2,
			size,
			size);
		const auto i = _thumbnails.find(quote.thumbnail);
		if (i != end(_thumbnails) && !i->second.isNull()) {
			p.drawImage(thumb.topLeft(), i->second);
		}
		left += size + st::historyQuoteThumbSkip;
	}
	const auto available = rect.x() + rect.width() - padding.right() - left;
	const auto name = _session->isSelf(quote.author)
		? u"You"_q
		: _session->name(quote.author);
	p.setFont(st::msgNameFont);
	p.setPen(outgoing
		? outColor(st::msgOutServiceFg, &BubbleColors::name)
		: color);
	p.drawText(
		QRect(left, rect.y() + padding.top(), available, st::msgNameFont->height),
		Qt::AlignLeft | Qt::AlignTop,
		st::msgNameFont->elided(name, available));
	p.setFont(st::normalFont);
	p.setPen(quote.text.isEmpty()
		? (outgoing
			? outColor(st::msgOutDateFg, &BubbleColors::date)
			: st::msgInDateFg->c)
		: (outgoing
			? outColor(st::historyTextOutFg, &BubbleColors::text)
			: st::historyTextInFg->c));
	p.drawText(
		QRect(
			left,
			rect.y() + padding.top() + st::msgNameFont->height,
			available,
			st::normalFont->height),
		Qt::AlignLeft | Qt::AlignTop,
		st::normalFont->elided(QuoteText(quote), available));
}

// Mirrors Telegram Desktop's HistoryView::Call::draw.
void ListWidget::paintCall(Painter &p, const Element &element) const {
	const auto &call = *element.data.call;
	const auto outgoing = element.data.outgoing;
	const auto bubble = element.bubble;
	const auto left = bubble.x() + st::historyCallLeft;
	const auto &icon = call.group
		? st::historyCallGroupIcon
		: call.video
		? st::historyCallCameraIcon
		: st::historyCallIcon;
	const auto iconLeft = bubble.x()
		+ bubble.width()
		- st::historyCallIconPosition.x()
		- icon.width();
	const auto available = iconLeft - left;
	p.setFont(st::semiboldFont);
	p.setPen(outgoing
		? outColor(st::historyFileNameOutFg, &BubbleColors::text)
		: st::historyFileNameInFg->c);
	p.drawTextLeft(
		left,
		bubble.y() + st::historyCallTop,
		width(),
		st::semiboldFont->elided(element.data.body, available));

	using Status = Data::CallItem::Status;
	const auto missed = call.incoming
		&& (call.status == Status::Missed || call.status == Status::Declined);
	const auto &arrow = missed
		? st::historyCallArrowMissedIn
		: call.incoming
		? st::historyCallArrowIn
		: st::historyCallArrowOut;
	const auto statusTop = bubble.y() + st::historyCallStatusTop;
	arrow.paint(
		p,
		left + st::historyCallArrowPosition.x(),
		statusTop + st::historyCallArrowPosition.y(),
		width());
	const auto statusLeft = left + arrow.width() + st::historyCallStatusSkip;
	p.setFont(st::normalFont);
	p.setPen(outgoing
		? outColor(st::msgOutDateFg, &BubbleColors::date)
		: st::msgInDateFg->c);
	p.drawTextLeft(
		statusLeft,
		statusTop,
		width(),
		st::normalFont->elided(element.callStatus, iconLeft - statusLeft));
	icon.paint(
		p,
		iconLeft,
		bubble.y() + st::historyCallIconPosition.y(),
		width(),
		outgoing
			? outColor(st::msgFileOutBg, &BubbleColors::fileBg)
			: st::msgFileInBg->c);
}

void ListWidget::paintReactions(QPainter &p, const Element &element) const {
	const auto outgoing = element.data.outgoing;
	const auto &reactions = element.data.reactions;
	const auto ratio = style::DevicePixelRatio();
	const auto size = Ui::Emoji::GetSizeNormal();
	const auto &padding = st::historyReactionPadding;
	for (auto i = 0, count = int(element.reactionRects.size()); i != count; ++i) {
		const auto &reaction = reactions[i];
		const auto rect = element.reactionRects[i].translated(
			element.bubble.topLeft());
		auto background = outgoing
			? outColor(st::msgFileOutBg, &BubbleColors::fileBg)
			: st::msgFileInBg->c;
		if (!reaction.chosen) {
			background.setAlphaF(st::historyReactionBgOpacity);
		}
		{
			auto hq = PainterHighQualityEnabler(p);
			p.setPen(Qt::NoPen);
			p.setBrush(background);
			p.drawRoundedRect(rect, rect.height() / 2., rect.height() / 2.);
		}
		const auto emojiTop = rect.y() + (rect.height() - size / ratio) / 2;
		if (const auto emoji = Ui::Emoji::Find(reaction.emoji)) {
			Ui::Emoji::Draw(p, emoji, size, rect.x() + padding.left(), emojiTop);
		}
		const auto &font = st::historyReactionFont;
		p.setFont(font);
		p.setPen(reaction.chosen
			? (outgoing
				? outColor(st::historyFileOutIconFg, &BubbleColors::fileFg)
				: st::historyFileInIconFg->c)
			: (outgoing
				? outColor(st::msgOutServiceFg, &BubbleColors::name)
				: st::msgInServiceFg->c));
		const auto left = rect.x()
			+ padding.left()
			+ size / ratio
			+ st::historyReactionCountSkip;
		p.drawText(
			QRect(left, rect.y(), rect.x() + rect.width() - left, rect.height()),
			Qt::AlignLeft | Qt::AlignVCenter,
			QString::number(reaction.reactors.size()));
	}
}

auto ListWidget::reactionPickerRequests() const
-> rpl::producer<ReactionPickerRequest> {
	return _reactionPickerRequests.events();
}

void ListWidget::react(int64 messageId, const QString &emoji) {
	const auto i = ranges::find(
		_elements,
		messageId,
		[](const Element &element) { return element.data.id; });
	if (i != end(_elements)) {
		toggleReaction(i->data, emoji);
	}
}

void ListWidget::toggleReaction(
		const Data::Message &message,
		const QString &emoji) {
	const auto chosen = ranges::find_if(
		message.reactions,
		[&](const Data::Reaction &reaction) {
			return reaction.chosen && reaction.emoji == emoji;
		});
	const auto adding = (chosen == end(message.reactions));
	if (adding) {
		RememberReaction(emoji);
	}
	_session->service()->react(message.id, adding ? emoji : QString());
}

void ListWidget::paintElement(Painter &p, const Element &element) const {
	const auto outgoing = element.data.outgoing;
	const auto bubble = element.bubble;
	paintHighlight(p, element);
	if (element.showUserpic) {
		const auto size = st::msgPhotoSize;
		const auto &author = element.data.author;
		Ui::PaintUserpic(
			p,
			QRect(
				st::historyPhotoLeft,
				bubble.y() + bubble.height() - size,
				size,
				size),
			_session->userpic(author, size),
			author,
			_session->name(author));
	}
	if (!element.sticker) {
		paintBubble(p, element);
	}
	if (element.data.call) {
		paintCall(p, element);
		return;
	}

	const auto &padding = st::msgPadding;
	if (element.showName && !element.sticker) {
		const auto available = bubble.width() - padding.left() - padding.right();
		const auto &font = st::msgNameFont;
		p.setFont(font);
		p.setPen(Ui::PeerNameColor(element.data.author));
		p.drawTextLeft(
			bubble.x() + padding.left(),
			bubble.y() + padding.top(),
			width(),
			font->elided(_session->name(element.data.author), available));
	}
	if (element.data.quote) {
		paintQuote(p, element);
	}
	paintReactions(p, element);
	for (const auto &media : element.media) {
		if (media.data.shownInline()) {
			paintVisual(p, element, media);
		} else {
			paintFile(p, element, media);
		}
	}
	if (!element.text.isEmpty()) {
		p.setPen(element.data.deleted
			? (outgoing
				? outColor(st::msgOutDateFg, &BubbleColors::date)
				: st::msgInDateFg->c)
			: (outgoing
				? outColor(st::historyTextOutFg, &BubbleColors::text)
				: st::historyTextInFg->c));
		const auto left = bubble.x() + padding.left();
		element.text.draw(p, {
			.position = { left, bubble.y() + element.textTop },
			.outerWidth = width(),
			.availableWidth = bubble.width()
				- padding.left()
				- padding.right(),
			.palette = (!outgoing
				? &st::historyTextInPalette
				: _bubbleColors
				? &_themedPalette
				: &st::historyTextOutPalette),
			.spoiler = Ui::Text::DefaultSpoilerCache(),
			.now = crl::now(),
			.paused = !window()->isActiveWindow(),
		});
	}
	if (element.preview) {
		paintPreview(p, element);
	}
	if (element.poll) {
		paintPoll(p, element);
	}
	if (element.contact) {
		paintContact(p, element);
	}
	if (element.viewOnce) {
		paintViewOnce(p, element);
	}
	paintDate(p, element);
}

int ListWidget::PreviewNaturalWidth(
		const Preview &preview,
		const Data::LinkPreview &data) {
	const auto &padding = st::historyPagePadding;
	auto text = std::max({
		st::msgNameFont->width(data.domain),
		preview.title.maxWidth(),
		preview.description.maxWidth(),
	});
	if (data.image) {
		text = preview.large
			? std::max(text, data.image->dimensions.width())
			: (text
				+ st::historyPagePhotoDelta
				+ kPreviewThumbMinLines * st::normalFont->height);
	}
	return padding.left() + text + padding.right();
}

// Mirrors Telegram Desktop's HistoryView::WebPage::resizeGetHeight: a
// small picture beside as many lines as it is tall, or a big one under
// the text. Returns the block's height.
int ListWidget::layoutPreview(
		Preview &preview,
		const Data::LinkPreview &data,
		int width) const {
	const auto &padding = st::historyPagePadding;
	const auto inner = std::max(width - padding.left() - padding.right(), 1);
	const auto lineHeight = st::normalFont->height;
	const auto siteLines = data.domain.isEmpty() ? 0 : 1;
	const auto countText = [&](int textWidth) {
		auto height = siteLines * lineHeight;
		preview.titleLines = preview.title.isEmpty()
			? 0
			: (preview.title.countHeight(textWidth)
				< 2 * st::semiboldFont->height)
			? 1
			: 2;
		height += preview.titleLines * lineHeight;
		if (preview.description.isEmpty()) {
			preview.descriptionLines = 0;
			return height;
		}
		const auto rest = kPreviewLines - siteLines - preview.titleLines;
		const auto full = preview.description.countHeight(textWidth);
		if (full < rest * lineHeight) {
			preview.descriptionLines = -1;
			return height + full;
		}
		preview.descriptionLines = rest;
		return height + rest * lineHeight;
	};
	auto height = 0;
	preview.photo = QRect();
	if (data.image && !preview.large) {
		auto side = kPreviewLines * lineHeight;
		do {
			preview.textWidth = std::max(
				inner - st::historyPagePhotoDelta - side,
				1);
			height = countText(preview.textWidth);
			if (height >= side) {
				break;
			}
			side -= lineHeight;
		} while (side > lineHeight);
		preview.photo = QRect(
			padding.left() + inner - side,
			padding.top(),
			side,
			side);
		height = std::max(height, side);
	} else {
		preview.textWidth = inner;
		height = countText(inner);
		if (const auto &image = data.image) {
			const auto size = image->dimensions;
			const auto photoHeight = std::clamp(
				inner * size.height() / std::max(size.width(), 1),
				st::minPhotoSize,
				st::maxMediaSize);
			const auto top = height
				? (height + st::historyPagePhotoSkip)
				: 0;
			preview.photo = QRect(
				padding.left(),
				padding.top() + top,
				inner,
				photoHeight);
			height = top + photoHeight;
		}
	}
	return padding.top() + height + padding.bottom();
}

void ListWidget::paintPreview(Painter &p, const Element &element) const {
	const auto &preview = *element.preview;
	const auto &data = *element.data.linkPreview;
	const auto rect = preview.rect.translated(element.bubble.topLeft());
	const auto outgoing = element.data.outgoing;
	const auto color = outgoing
		? outColor(st::msgOutReplyBarColor, &BubbleColors::name)
		: Ui::PeerNameColor(element.data.author)->c;
	PaintQuoteBox(p, rect, color);

	const auto &padding = st::historyPagePadding;
	const auto left = rect.x() + padding.left();
	const auto lineHeight = st::normalFont->height;
	auto top = rect.y() + padding.top();
	if (!data.domain.isEmpty()) {
		p.setFont(st::msgNameFont);
		p.setPen(outgoing
			? outColor(st::msgOutServiceFg, &BubbleColors::name)
			: color);
		p.drawTextLeft(
			left,
			top,
			width(),
			st::msgNameFont->elided(data.domain, preview.textWidth));
		top += lineHeight;
	}
	p.setPen(outgoing
		? outColor(st::historyTextOutFg, &BubbleColors::text)
		: st::historyTextInFg->c);
	const auto palette = !outgoing
		? &st::historyTextInPalette
		: _bubbleColors
		? &_themedPalette
		: &st::historyTextOutPalette;
	if (preview.titleLines) {
		preview.title.draw(p, {
			.position = { left, top },
			.outerWidth = width(),
			.availableWidth = preview.textWidth,
			.palette = palette,
			.elisionLines = preview.titleLines,
		});
		top += preview.titleLines * lineHeight;
	}
	if (preview.descriptionLines) {
		preview.description.draw(p, {
			.position = { left, top },
			.outerWidth = width(),
			.availableWidth = preview.textWidth,
			.palette = palette,
			.elisionLines = std::max(preview.descriptionLines, 0),
		});
	}
	if (const auto &image = data.image; image && !preview.photo.isEmpty()) {
		paintPreviewPhoto(
			p,
			*image,
			preview.photo.translated(rect.topLeft()),
			color);
	}
}

int ListWidget::layoutPoll(PollView &poll, int width) const {
	const auto lineHeight = st::normalFont->height;
	auto top = poll.question.countHeight(width)
		+ st::historyPollStatusSkip
		+ lineHeight
		+ st::historyPollOptionsTop;
	const auto check = poll.canVote
		? (st::historyPollCheckSize + st::historyPollCheckSkip)
		: 0;
	const auto count = st::normalFont->width(u"000"_q) + st::historyPollCountSkip;
	const auto textWidth = std::max(width - check - count, 1);
	for (auto &option : poll.options) {
		const auto text = std::max(
			option.text.countHeight(textWidth),
			poll.canVote ? st::historyPollCheckSize : 0);
		const auto height = text
			+ st::historyPollBarTop
			+ st::historyPollBarHeight;
		option.rect = QRect(0, top, width, height);
		top += height + st::historyPollOptionSkip;
	}
	top += st::historyPollFooterTop - st::historyPollOptionSkip;
	poll.footer = QRect(0, top, width, st::historyPollFooterHeight);
	return top + st::historyPollFooterHeight;
}

void ListWidget::paintPoll(Painter &p, const Element &element) const {
	const auto &poll = *element.poll;
	const auto &data = *element.data.poll;
	const auto outgoing = element.data.outgoing;
	const auto origin = element.bubble.topLeft();
	const auto rect = poll.rect.translated(origin);
	const auto textFg = outgoing
		? outColor(st::historyTextOutFg, &BubbleColors::text)
		: st::historyTextInFg->c;
	const auto secondaryFg = outgoing
		? outColor(st::msgOutDateFg, &BubbleColors::date)
		: st::msgInDateFg->c;
	// The colors of a voice message's waveform.
	const auto active = outgoing
		? outColor(st::msgWaveformOutActive, &BubbleColors::fileBg)
		: st::msgWaveformInActive->c;
	const auto inactive = !outgoing
		? st::msgWaveformInInactive->c
		: _bubbleColors
		? anim::with_alpha(active, 0.4)
		: st::msgWaveformOutInactive->c;
	const auto checkFg = outgoing
		? outColor(st::historyFileOutIconFg, &BubbleColors::fileFg)
		: st::historyFileInIconFg->c;
	const auto palette = !outgoing
		? &st::historyTextInPalette
		: _bubbleColors
		? &_themedPalette
		: &st::historyTextOutPalette;

	p.setPen(textFg);
	poll.question.draw(p, {
		.position = rect.topLeft(),
		.outerWidth = width(),
		.availableWidth = rect.width(),
		.palette = palette,
	});
	// Signal-Desktop's status under the question.
	const auto status = data.ended
		? u"Poll \u00B7 Final results"_q
		: data.allowMultiple
		? u"Poll \u00B7 Select one or more"_q
		: u"Poll \u00B7 Select one"_q;
	p.setFont(st::normalFont);
	p.setPen(secondaryFg);
	p.drawTextLeft(
		rect.x(),
		rect.y() + poll.question.countHeight(rect.width()) + st::historyPollStatusSkip,
		width(),
		status);

	const auto drawCheck = [&](QRectF box, QColor color) {
		auto pen = QPen(color);
		pen.setWidthF(st::historyPollCheckLine);
		pen.setCapStyle(Qt::RoundCap);
		pen.setJoinStyle(Qt::RoundJoin);
		p.setPen(pen);
		p.setBrush(Qt::NoBrush);
		const auto unit = box.width() / 18.;
		auto path = QPainterPath();
		path.moveTo(box.x() + 5 * unit, box.y() + 9.5 * unit);
		path.lineTo(box.x() + 8 * unit, box.y() + 12.5 * unit);
		path.lineTo(box.x() + 13.5 * unit, box.y() + 6 * unit);
		p.drawPath(path);
	};
	const auto check = poll.canVote
		? (st::historyPollCheckSize + st::historyPollCheckSkip)
		: 0;
	const auto countWidth = st::normalFont->width(u"000"_q)
		+ st::historyPollCountSkip;
	for (const auto &option : poll.options) {
		const auto row = option.rect.translated(origin);
		auto hq = PainterHighQualityEnabler(p);
		if (poll.canVote) {
			const auto size = st::historyPollCheckSize;
			const auto line = st::historyPollCheckLine;
			const auto box = QRectF(row.x(), row.y(), size, size);
			const auto inner = box.marginsRemoved(
				{ line / 2., line / 2., line / 2., line / 2. });
			if (option.chosen) {
				p.setPen(Qt::NoPen);
				p.setBrush(active);
			} else {
				auto pen = QPen(secondaryFg);
				pen.setWidthF(line);
				p.setPen(pen);
				p.setBrush(Qt::NoBrush);
			}
			if (data.allowMultiple) {
				const auto radius = size / 4.;
				p.drawRoundedRect(option.chosen ? box : inner, radius, radius);
			} else {
				p.drawEllipse(option.chosen ? box : inner);
			}
			if (option.chosen) {
				drawCheck(box, checkFg);
			}
		}
		const auto textWidth = std::max(row.width() - check - countWidth, 1);
		p.setPen(textFg);
		option.text.draw(p, {
			.position = { row.x() + check, row.y() },
			.outerWidth = width(),
			.availableWidth = textWidth,
			.palette = palette,
		});
		if (poll.voters > 0) {
			const auto count = QString::number(option.votes);
			p.setFont(st::normalFont);
			p.setPen(secondaryFg);
			p.drawTextRight(
				width() - (row.x() + row.width()),
				row.y(),
				width(),
				count);
			// A finished poll marks what we chose next to its count.
			if (!poll.canVote && option.chosen) {
				const auto size = st::normalFont->height;
				drawCheck(
					QRectF(
						row.x() + row.width() - st::normalFont->width(count)
							- st::historyPollStatusSkip - size,
						row.y(),
						size,
						size),
					active);
			}
		}
		const auto height = st::historyPollBarHeight;
		const auto bar = QRectF(
			row.x() + check,
			row.y() + row.height() - height,
			row.width() - check,
			height);
		const auto share = (poll.voters > 0)
			? (option.votes / float64(poll.voters))
			: 0.;
		p.setPen(Qt::NoPen);
		p.setBrush(inactive);
		p.drawRoundedRect(bar, height / 2., height / 2.);
		if (share > 0.) {
			p.setBrush(active);
			p.drawRoundedRect(
				QRectF(
					bar.x(),
					bar.y(),
					std::max(bar.width() * share, float64(height)),
					height),
				height / 2.,
				height / 2.);
		}
	}

	const auto footer = poll.footer.translated(origin);
	if (poll.voters > 0) {
		p.setFont(st::semiboldFont);
		p.setPen(active);
		p.drawText(footer, u"View votes"_q, QTextOption(Qt::AlignCenter));
	} else {
		p.setFont(st::normalFont);
		p.setPen(secondaryFg);
		p.drawText(footer, u"No votes"_q, QTextOption(Qt::AlignCenter));
	}
}

void ListWidget::paintContact(Painter &p, const Element &element) const {
	const auto &contact = *element.contact;
	const auto &data = *element.data.contact;
	const auto outgoing = element.data.outgoing;
	const auto rect = contact.rect.translated(element.bubble.topLeft());
	const auto size = st::historyContactPhotoSize;
	paintContactPhoto(p, data, QRect(rect.topLeft(), QSize(size, size)));

	const auto left = rect.x() + size + st::historyContactPhotoSkip;
	const auto available = std::max(rect.x() + rect.width() - left, 1);
	const auto lines = st::semiboldFont->height
		+ (contact.details.isEmpty() ? 0 : st::normalFont->height);
	const auto top = rect.y() + (size - lines) / 2;
	p.setPen(outgoing
		? outColor(st::historyTextOutFg, &BubbleColors::text)
		: st::historyTextInFg->c);
	contact.name.draw(p, {
		.position = { left, top },
		.outerWidth = width(),
		.availableWidth = available,
		.elisionLines = 1,
	});
	if (!contact.details.isEmpty()) {
		p.setFont(st::normalFont);
		p.setPen(outgoing
			? outColor(st::msgOutDateFg, &BubbleColors::date)
			: st::msgInDateFg->c);
		p.drawTextLeft(
			left,
			top + st::semiboldFont->height,
			width(),
			st::normalFont->elided(contact.details, available));
	}
	if (!contact.button.isEmpty()) {
		const auto button = contact.button.translated(
			element.bubble.topLeft());
		const auto fg = outgoing
			? outColor(st::msgWaveformOutActive, &BubbleColors::fileBg)
			: st::msgWaveformInActive->c;
		auto line = fg;
		line.setAlphaF(st::historyContactLineOpacity);
		p.fillRect(
			button.x(),
			button.y(),
			button.width(),
			st::lineWidth,
			line);
		p.setFont(st::semiboldFont);
		p.setPen(fg);
		p.drawText(button, u"Message"_q, QTextOption(Qt::AlignCenter));
	}
}

// Signal-Desktop's TapToView: what it is until it's opened, then
// "Viewed"; ours are gone as they're sent.
void ListWidget::paintViewOnce(Painter &p, const Element &element) const {
	const auto &message = element.data;
	const auto outgoing = message.outgoing;
	const auto rect = element.viewOnceRect.translated(element.bubble.topLeft());
	const auto &layout = st::msgFileLayout;
	const auto circle = QRect(
		rect.x() + layout.padding.left(),
		rect.y() + layout.padding.top(),
		layout.thumbSize,
		layout.thumbSize);
	const auto attachment = message.attachments.empty()
		? nullptr
		: &message.attachments.front();
	const auto available = !outgoing && !message.viewed && attachment;
	{
		auto hq = PainterHighQualityEnabler(p);
		auto bg = outgoing
			? outColor(st::msgFileOutBg, &BubbleColors::fileBg)
			: st::msgFileInBg->c;
		if (!available) {
			bg.setAlphaF(bg.alphaF() * st::historyViewOnceGoneOpacity);
		}
		p.setPen(Qt::NoPen);
		p.setBrush(bg);
		p.drawEllipse(circle);
	}
	const auto iconFg = outgoing
		? outColor(st::historyFileOutIconFg, &BubbleColors::fileFg)
		: st::historyFileInIconFg->c;
	using State = Data::AttachmentState;
	if (available && attachment->state != State::Ready) {
		paintProgress(p, circle, element, *attachment, iconFg);
	} else {
		st::historyViewOnceIcon.paintInCenter(p, circle, iconFg);
	}

	const auto title = outgoing
		? u"View-once media"_q
		: message.viewed
		? u"Viewed"_q
		: Data::ViewOnceLabel(message);
	const auto status = !available
		? (outgoing || message.viewed
			? QString()
			: u"Not available"_q)
		: (attachment->state == State::Ready)
		? u"Click to view"_q
		: FileStatus(*attachment);
	const auto left = circle.x() + layout.thumbSize + layout.thumbSkip;
	const auto width = rect.x() + rect.width() - layout.padding.right() - left;
	p.setFont(st::semiboldFont);
	p.setPen(outgoing
		? outColor(st::historyFileNameOutFg, &BubbleColors::text)
		: st::historyFileNameInFg->c);
	p.drawTextLeft(
		left,
		status.isEmpty()
			? (circle.y() + (circle.height() - st::semiboldFont->height) / 2)
			: (rect.y() + layout.nameTop),
		this->width(),
		st::semiboldFont->elided(title, width));
	if (!status.isEmpty()) {
		p.setFont(st::normalFont);
		p.setPen(outgoing
			? outColor(st::msgOutDateFg, &BubbleColors::date)
			: st::msgInDateFg->c);
		p.drawTextLeft(
			left,
			rect.y() + layout.statusTop,
			this->width(),
			st::normalFont->elided(status, width));
	}
}

void ListWidget::clickViewOnce(const Data::Message &message) {
	using State = Data::AttachmentState;
	if (message.outgoing) {
		Ui::Toast::Show(window(), u"View-once media is deleted after sending."_q);
	} else if (message.viewed) {
		Ui::Toast::Show(window(), u"You already viewed this message."_q);
	} else if (message.attachments.empty()) {
		Ui::Toast::Show(
			window(),
			u"This view-once media is no longer available."_q);
	} else if (const auto &attachment = message.attachments.front()
		; attachment.state == State::Ready && !attachment.path.isEmpty()) {
		_viewOnceRequests.fire_copy(message);
	} else {
		activate(attachment);
	}
}

void ListWidget::paintContactPhoto(
		QPainter &p,
		const Data::SharedContact &contact,
		QRect rect) const {
	const auto avatar = contact.avatar
		? _images.find(contact.avatar->id)
		: end(_images);
	if (avatar == end(_images)) {
		Ui::PaintInitialsUserpic(
			p,
			rect,
			contact.chat.isEmpty() ? contact.name : contact.chat,
			contact.name);
		return;
	}
	const auto &source = avatar->second;
	auto &prepared = _previewPhotos[contact.avatar->id];
	if (prepared.source != source.cacheKey()
		|| prepared.size != rect.size()) {
		auto shape = QPainterPath();
		shape.addEllipse(QRectF(QPoint(), rect.size()));
		prepared = {
			.image = PrepareVisual(source, rect.size(), &shape),
			.source = source.cacheKey(),
			.size = rect.size(),
		};
	}
	p.drawImage(rect.topLeft(), prepared.image);
}

// Signal-Desktop's handlePollOptionClicked: one choice replaces another
// unless the poll takes several, and a chosen one is taken back.
void ListWidget::votePoll(const Element &element, int option) {
	const auto &poll = *element.poll;
	auto chosen = std::vector<int>();
	for (auto i = 0, count = int(poll.options.size()); i != count; ++i) {
		if (poll.options[i].chosen) {
			chosen.push_back(i);
		}
	}
	if (ranges::contains(chosen, option)) {
		chosen.erase(ranges::remove(chosen, option), end(chosen));
	} else if (element.data.poll->allowMultiple) {
		chosen.push_back(option);
	} else {
		chosen = { option };
	}
	_session->service()->votePoll(element.data.id, chosen);
}

void ListWidget::paintPreviewPhoto(
		QPainter &p,
		const Data::Attachment &image,
		QRect rect,
		QColor placeholder) const {
	const auto radius = st::historyPagePhotoRadius;
	const auto i = _images.find(image.id);
	if (i == end(_images)) {
		placeholder.setAlphaF(st::historyQuoteBgOpacity);
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(placeholder);
		p.drawRoundedRect(rect, radius, radius);
		return;
	}
	const auto &source = i->second;
	auto &prepared = _previewPhotos[image.id];
	if (prepared.source != source.cacheKey()
		|| prepared.size != rect.size()) {
		auto shape = QPainterPath();
		shape.addRoundedRect(QRectF(QPoint(), rect.size()), radius, radius);
		prepared = {
			.image = PrepareVisual(source, rect.size(), &shape),
			.source = source.cacheKey(),
			.size = rect.size(),
		};
	}
	p.drawImage(rect.topLeft(), prepared.image);
}

const QImage &ListWidget::preparedVisual(
		const Element &element,
		const Media &media,
		const QImage &source) const {
	const auto rect = media.rect.translated(element.bubble.topLeft());
	const auto bubble = element.bubble.translated(-rect.topLeft());
	auto &prepared = _prepared[media.data.id];
	const auto valid = (prepared.source == source.cacheKey())
		&& (prepared.size == rect.size())
		&& (prepared.bubble == bubble)
		&& (prepared.attachedTop == element.attachedTop)
		&& (prepared.attachedBottom == element.attachedBottom);
	if (!valid) {
		const auto shape = ElementBubblePath(
			bubble,
			element.data.outgoing,
			element.attachedTop,
			element.attachedBottom);
		prepared = {
			.image = PrepareVisual(
				source,
				rect.size(),
				element.sticker ? nullptr : &shape),
			.source = source.cacheKey(),
			.size = rect.size(),
			.bubble = bubble,
			.attachedTop = element.attachedTop,
			.attachedBottom = element.attachedBottom,
		};
	}
	return prepared.image;
}

void ListWidget::paintVisual(
		QPainter &p,
		const Element &element,
		const Media &media) const {
	if (media.rect.isEmpty()) {
		return;
	}
	const auto rect = media.rect.translated(element.bubble.topLeft());
	const auto id = media.data.id;
	const auto gif = _gifs.find(id);
	const auto i = _images.find(id);
	const auto image = (gif != end(_gifs) && !gif->second.frame.isNull())
		? &gif->second.frame
		: (i != end(_images))
		? &i->second
		: nullptr;

	auto source = image;
	if (!source && !element.sticker) {
		auto &blur = _blurs[id];
		if (blur.isNull() && !media.data.blurHash.isEmpty()) {
			blur = Ui::DecodeBlurHash(
				media.data.blurHash,
				QSize(kBlurSize, kBlurSize));
		}
		source = blur.isNull() ? nullptr : &blur;
	}
	if (source) {
		p.drawImage(rect.topLeft(), preparedVisual(element, media, *source));
	} else if (!element.sticker) {
		auto shape = QPainterPath();
		shape.addRect(rect);
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::msgDateImgBg);
		p.drawPath(ElementBubblePath(
			element.bubble,
			element.data.outgoing,
			element.attachedTop,
			element.attachedBottom).intersected(shape));
	}

	if (media.data.state != Data::AttachmentState::Ready) {
		const auto size = st::msgFileLayout.thumbSize;
		const auto circle = QRect(
			rect.x() + (rect.width() - size) / 2,
			rect.y() + (rect.height() - size) / 2,
			size,
			size);
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::msgDateImgBg);
		p.drawEllipse(circle);
		paintProgress(
			p,
			circle,
			element,
			media.data,
			st::historyFileThumbIconFg->c);
	}
	if (media.data.video()) {
		paintVideoInfo(p, element, media);
	}
	// "+3" over the last tile of an album that has more.
	if (element.albumMore > 0) {
		auto lastTile = (const Media*)nullptr;
		for (const auto &tile : element.media) {
			if (IsAlbumTile(tile.data) && !tile.rect.isEmpty()) {
				lastTile = &tile;
			}
		}
		if (lastTile == &media) {
			p.fillRect(rect, st::msgDateImgBg);
			p.setFont(st::historyAlbumMoreFont);
			p.setPen(st::msgDateImgFg);
			p.drawText(
				rect,
				u"+%1"_q.arg(element.albumMore),
				QTextOption(Qt::AlignCenter));
		}
	}
}

void ListWidget::paintVideoInfo(
		QPainter &p,
		const Element &element,
		const Media &media) const {
	const auto rect = media.rect.translated(element.bubble.topLeft());
	const auto ready = (media.data.state == Data::AttachmentState::Ready);
	const auto playing = (media.data.kind == Data::AttachmentKind::Gif)
		&& _gifs.contains(media.data.id);
	if (ready && !playing) {
		const auto size = st::msgVideoPlaySize;
		const auto circle = QRect(
			rect.x() + (rect.width() - size) / 2,
			rect.y() + (rect.height() - size) / 2,
			size,
			size);
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::msgDateImgBg);
		p.drawEllipse(circle);
		st::historyFilePlay.paintInCenter(p, circle, st::msgDateImgFg->c);
	}
	const auto text = !ready
		? Ui::FormatSize(media.data.size)
		: (media.data.kind == Data::AttachmentKind::Gif)
		? u"GIF"_q
		: (media.data.duration > 0.)
		? Ui::FormatPlaybackTime(crl::time(media.data.duration * 1000.))
		: QString();
	if (text.isEmpty()) {
		return;
	}
	const auto &font = st::msgDateFont;
	const auto &padding = st::msgDateImgPadding;
	const auto pill = QRect(
		rect.x() + st::msgDateImgDelta,
		rect.y() + st::msgDateImgDelta,
		font->width(text) + 2 * padding.x(),
		font->height + 2 * padding.y());
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::msgDateImgBg);
		p.drawRoundedRect(pill, pill.height() / 2., pill.height() / 2.);
	}
	p.setFont(font);
	p.setPen(st::msgDateImgFg);
	p.drawText(pill, text, QTextOption(Qt::AlignCenter));
}

void ListWidget::paintFile(
		Painter &p,
		const Element &element,
		const Media &media) const {
	using State = Data::AttachmentState;
	if (media.data.audio()
		&& media.data.state == State::Ready
		&& !media.data.path.isEmpty()) {
		paintAudio(p, element, media);
		return;
	}
	const auto outgoing = element.data.outgoing;
	const auto rect = media.rect.translated(element.bubble.topLeft());
	const auto &layout = st::msgFileLayout;
	const auto circle = QRect(
		rect.x() + layout.padding.left(),
		rect.y() + layout.padding.top(),
		layout.thumbSize,
		layout.thumbSize);
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(outgoing
			? outColor(st::msgFileOutBg, &BubbleColors::fileBg)
			: st::msgFileInBg->c);
		p.drawEllipse(circle);
	}
	const auto iconFg = outgoing
		? outColor(st::historyFileOutIconFg, &BubbleColors::fileFg)
		: st::historyFileInIconFg->c;
	if (media.data.state == State::Ready) {
		const auto &icon = media.data.audio()
			? st::historyFilePlay
			: st::historyFileDocument;
		icon.paintInCenter(p, circle, iconFg);
	} else {
		paintProgress(p, circle, element, media.data, iconFg);
	}

	const auto left = circle.x() + layout.thumbSize + layout.thumbSkip;
	const auto available = rect.x()
		+ rect.width()
		- layout.padding.right()
		- left;
	p.setFont(st::semiboldFont);
	p.setPen(outgoing
		? outColor(st::historyFileNameOutFg, &BubbleColors::text)
		: st::historyFileNameInFg->c);
	p.drawTextLeft(
		left,
		rect.y() + layout.nameTop,
		width(),
		st::semiboldFont->elided(FileTitle(media.data), available));
	p.setFont(st::normalFont);
	p.setPen(outgoing
		? outColor(st::msgOutDateFg, &BubbleColors::date)
		: st::msgInDateFg->c);
	p.drawTextLeft(
		left,
		rect.y() + layout.statusTop,
		width(),
		st::normalFont->elided(FileStatus(media.data), available));
}

QString ListWidget::audioStatus(
		const Element &element,
		const Media &media) const {
	const auto &state = _session->audio().state();
	const auto active = (state.attachmentId == media.data.id);
	const auto duration = (active && state.duration > 0)
		? state.duration
		: crl::time(media.data.duration * 1000.);
	if (duration <= 0) {
		return Ui::FormatSize(media.data.size);
	} else if (!active) {
		return Ui::FormatPlaybackTime(duration);
	} else if (media.data.kind == Data::AttachmentKind::Voice) {
		// Signal counts down what's left of a voice message.
		return Ui::FormatPlaybackTime(duration - state.position);
	}
	return Ui::FormatPlaybackTime(state.position)
		+ u" / "_q
		+ Ui::FormatPlaybackTime(duration);
}

auto ListWidget::audioParts(
		const Element &element,
		const Media &media) const -> AudioParts {
	const auto rect = media.rect.translated(element.bubble.topLeft());
	const auto &layout = st::msgFileLayout;
	auto result = AudioParts{
		.circle = QRect(
			rect.x() + layout.padding.left(),
			rect.y() + layout.padding.top(),
			layout.thumbSize,
			layout.thumbSize),
	};
	const auto left = result.circle.x() + layout.thumbSize + layout.thumbSkip;
	const auto right = rect.x() + rect.width() - layout.padding.right();
	const auto statusTop = rect.y() + layout.statusTop;
	const auto active = (_session->audio().state().attachmentId
		== media.data.id);
	const auto status = st::normalFont->width(audioStatus(element, media));
	if (media.data.kind == Data::AttachmentKind::Voice) {
		const auto step = st::msgWaveformBar + st::msgWaveformSkip;
		const auto width = std::min(right - left, st::msgWaveformMaxWidth);
		const auto count = std::max((width + st::msgWaveformSkip) / step, 1);
		result.bar = QRect(
			left,
			rect.y() + st::msgWaveformTop,
			count * step - st::msgWaveformSkip,
			st::msgWaveformMax);
		if (active) {
			const auto unplayed = !element.data.outgoing
				&& !element.data.viewed;
			const auto &font = st::msgVoiceRateFont;
			const auto &padding = st::msgVoiceRatePadding;
			const auto rate = RateText(_session->audio().rate());
			const auto height = font->height
				+ padding.top()
				+ padding.bottom();
			result.rate = QRect(
				left
					+ status
					+ (unplayed
						? (st::msgVoiceUnplayedSkip + st::msgVoiceUnplayedSize)
						: 0)
					+ st::msgVoiceRateSkip,
				statusTop + (st::normalFont->height - height) / 2,
				font->width(rate) + padding.left() + padding.right(),
				height);
		}
	} else if (active) {
		// It ends where the message's time starts, on the same line.
		const auto x = left + status + st::msgAudioSeekSkip;
		const auto date = st::msgDateFont->width(element.time)
			+ (element.data.outgoing ? StatusWidth() : 0)
			+ st::msgDateSpace;
		result.bar = QRect(
			x,
			statusTop,
			std::max(right - date - x, 0),
			st::normalFont->height);
	}
	return result;
}

void ListWidget::paintAudio(
		Painter &p,
		const Element &element,
		const Media &media) const {
	const auto outgoing = element.data.outgoing;
	const auto rect = media.rect.translated(element.bubble.topLeft());
	const auto &layout = st::msgFileLayout;
	const auto &state = _session->audio().state();
	const auto active = (state.attachmentId == media.data.id);
	const auto parts = audioParts(element, media);
	const auto voice = (media.data.kind == Data::AttachmentKind::Voice);
	const auto fileBg = outgoing
		? outColor(st::msgFileOutBg, &BubbleColors::fileBg)
		: st::msgFileInBg->c;
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(fileBg);
		p.drawEllipse(parts.circle);
	}
	const auto &icon = (active && state.playing)
		? st::historyFilePause
		: st::historyFilePlay;
	icon.paintInCenter(
		p,
		parts.circle,
		outgoing
			? outColor(st::historyFileOutIconFg, &BubbleColors::fileFg)
			: st::historyFileInIconFg->c);

	const auto duration = (active && state.duration > 0)
		? state.duration
		: crl::time(media.data.duration * 1000.);
	const auto progress = (active && duration > 0)
		? std::clamp(state.position / float64(duration), 0., 1.)
		: 0.;
	// Themed bubbles have no palette colors for the rest of the bar.
	const auto barActive = outgoing
		? outColor(st::msgWaveformOutActive, &BubbleColors::fileBg)
		: st::msgWaveformInActive->c;
	const auto barInactive = !outgoing
		? st::msgWaveformInInactive->c
		: _bubbleColors
		? anim::with_alpha(barActive, 0.4)
		: st::msgWaveformOutInactive->c;
	const auto left = parts.circle.x() + layout.thumbSize + layout.thumbSkip;
	const auto available = rect.x()
		+ rect.width()
		- layout.padding.right()
		- left;
	if (voice) {
		const auto step = st::msgWaveformBar + st::msgWaveformSkip;
		const auto count = (parts.bar.width() + st::msgWaveformSkip) / step;
		const auto bars = ::Media::WaveformBars(media.data.waveform, count);
		const auto center = parts.bar.y() + parts.bar.height() / 2.;
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		for (auto i = 0; i != count; ++i) {
			const auto height = std::max(
				float64(st::msgWaveformMin),
				bars[i] * st::msgWaveformMax);
			const auto played = ((i + 0.5) / count) < progress;
			p.setBrush(played ? barActive : barInactive);
			const auto radius = st::msgWaveformBar / 2.;
			p.drawRoundedRect(
				QRectF(
					parts.bar.x() + i * step,
					center - height / 2.,
					st::msgWaveformBar,
					height),
				radius,
				radius);
		}
	} else {
		p.setFont(st::semiboldFont);
		p.setPen(outgoing
			? outColor(st::historyFileNameOutFg, &BubbleColors::text)
			: st::historyFileNameInFg->c);
		p.drawTextLeft(
			left,
			rect.y() + layout.nameTop,
			width(),
			st::semiboldFont->elided(FileTitle(media.data), available));
		if (!parts.bar.isEmpty()) {
			const auto height = st::msgAudioSeekHeight;
			const auto line = QRectF(
				parts.bar.x(),
				parts.bar.y() + (parts.bar.height() - height) / 2.,
				parts.bar.width(),
				height);
			auto hq = PainterHighQualityEnabler(p);
			p.setPen(Qt::NoPen);
			p.setBrush(barInactive);
			p.drawRoundedRect(line, height / 2., height / 2.);
			p.setBrush(barActive);
			p.drawRoundedRect(
				QRectF(
					line.x(),
					line.y(),
					std::max(line.width() * progress, float64(height)),
					height),
				height / 2.,
				height / 2.);
		}
	}

	const auto dateFg = outgoing
		? outColor(st::msgOutDateFg, &BubbleColors::date)
		: st::msgInDateFg->c;
	const auto status = audioStatus(element, media);
	const auto statusTop = rect.y() + layout.statusTop;
	p.setFont(st::normalFont);
	p.setPen(dateFg);
	p.drawTextLeft(left, statusTop, width(), status);
	const auto unplayed = voice && !outgoing && !element.data.viewed;
	if (unplayed) {
		const auto size = st::msgVoiceUnplayedSize;
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(barActive);
		p.drawEllipse(
			left + st::normalFont->width(status) + st::msgVoiceUnplayedSkip,
			statusTop + (st::normalFont->height - size) / 2,
			size,
			size);
	}
	if (!parts.rate.isEmpty()) {
		const auto rate = RateText(_session->audio().rate());
		{
			auto hq = PainterHighQualityEnabler(p);
			p.setPen(Qt::NoPen);
			p.setBrush(anim::with_alpha(barActive, 0.2));
			p.drawRoundedRect(
				parts.rate,
				parts.rate.height() / 2.,
				parts.rate.height() / 2.);
		}
		p.setFont(st::msgVoiceRateFont);
		p.setPen(barActive);
		p.drawText(parts.rate, rate, QTextOption(Qt::AlignCenter));
	}
}

void ListWidget::clickAudio(
		const Element &element,
		const Media &media,
		QPoint point) {
	auto &player = _session->audio();
	const auto parts = audioParts(element, media);
	const auto active = (player.state().attachmentId == media.data.id);
	if (parts.rate.contains(point)) {
		player.nextRate();
	} else if (!parts.bar.isEmpty() && parts.bar.contains(point)) {
		const auto progress = (point.x() - parts.bar.x())
			/ float64(std::max(parts.bar.width(), 1));
		player.play(element.data, media.data, progress);
	} else if (active && player.state().playing) {
		player.pause();
	} else {
		player.play(element.data, media.data);
	}
}

void ListWidget::repaintAudio() {
	const auto now = _session->audio().state().attachmentId;
	const auto previous = std::exchange(_audioAttachmentId, now);
	for (const auto &element : _elements) {
		for (const auto &media : element.media) {
			const auto id = media.data.id;
			if (id && (id == now || id == previous)) {
				update(media.rect.translated(element.bubble.topLeft()));
			}
		}
	}
}

// Signal-Desktop plays the next voice message of the chat when one ends
// (ts/state/ducks/audioPlayer.preload.ts).
void ListWidget::playNextVoice(int64 messageId) {
	const auto i = ranges::find(_elements, messageId, [](const Element &e) {
		return e.data.id;
	});
	if (i == end(_elements)) {
		return;
	}
	for (auto j = i + 1; j != end(_elements); ++j) {
		for (const auto &media : j->media) {
			const auto &attachment = media.data;
			if (attachment.kind == Data::AttachmentKind::Voice
				&& attachment.state == Data::AttachmentState::Ready
				&& !attachment.path.isEmpty()) {
				_session->audio().play(j->data, attachment);
				return;
			}
		}
	}
}

void ListWidget::paintProgress(
		QPainter &p,
		QRect circle,
		const Element &element,
		const Data::Attachment &attachment,
		QColor fg) const {
	if (!attachment.loading()) {
		const auto &icon = element.data.sendAgain
			? st::historyMenuIconSendAgain
			: st::historyFileDownload;
		icon.paintInCenter(p, circle, fg);
		return;
	}
	st::historyFileCancel.paintInCenter(p, circle, fg);
	auto hq = PainterHighQualityEnabler(p);
	auto pen = QPen(fg);
	pen.setWidth(st::msgFileRadialLine);
	pen.setCapStyle(Qt::RoundCap);
	p.setPen(pen);
	p.setBrush(Qt::NoBrush);
	const auto skip = st::msgFileRadialLine;
	const auto phase = (crl::now() % kSpinnerPeriod) / double(kSpinnerPeriod);
	const auto from = int(-phase * 360 * 16);
	p.drawArc(circle.marginsRemoved({ skip, skip, skip, skip }), from, 100 * 16);
}

void ListWidget::paintDate(Painter &p, const Element &element) const {
	const auto bubble = element.bubble;
	const auto outgoing = element.data.outgoing;
	const auto overlay = element.text.isEmpty()
		&& !element.media.empty()
		&& element.media.back().data.shownInline();
	if (overlay) {
		const auto &font = st::msgDateFont;
		const auto &pillPadding = st::msgDateImgPadding;
		const auto statusWidth = outgoing ? StatusWidth() : 0;
		const auto contentWidth = font->width(element.time) + statusWidth;
		// An album's last tile shown, before those it leaves out.
		auto last = element.media.back().rect;
		for (const auto &media : element.media) {
			if (!media.rect.isEmpty()) {
				last = media.rect;
			}
		}
		const auto media = last.translated(bubble.topLeft());
		const auto pill = QRect(
			media.x() + media.width() - st::msgDateImgDelta
				- contentWidth - 2 * pillPadding.x(),
			media.y() + media.height() - st::msgDateImgDelta
				- font->height - 2 * pillPadding.y(),
			contentWidth + 2 * pillPadding.x(),
			font->height + 2 * pillPadding.y());
		{
			auto hq = PainterHighQualityEnabler(p);
			p.setPen(Qt::NoPen);
			p.setBrush(st::msgDateImgBg);
			p.drawRoundedRect(pill, pill.height() / 2., pill.height() / 2.);
		}
		p.setFont(font);
		p.setPen(st::msgDateImgFg);
		const auto top = pill.y() + pillPadding.y();
		p.drawTextLeft(pill.x() + pillPadding.x(), top, width(), element.time);
		if (outgoing) {
			paintStatus(
				p,
				element,
				pill.x() + pill.width() - pillPadding.x(),
				top,
				true);
		}
		return;
	}
	const auto &padding = st::msgPadding;
	const auto dateTop = bubble.y()
		+ bubble.height()
		- st::msgDateBottom
		- st::msgDateFont->height;
	auto right = bubble.x() + bubble.width() - padding.right();
	if (outgoing) {
		paintStatus(p, element, right, dateTop, false);
		right -= StatusWidth();
	}
	p.setFont(st::msgDateFont);
	p.setPen(outgoing
		? outColor(st::msgOutDateFg, &BubbleColors::date)
		: st::msgInDateFg->c);
	p.drawTextLeft(
		right - st::msgDateFont->width(element.time),
		dateTop,
		width(),
		element.time);
}

void ListWidget::paintStatus(
		QPainter &p,
		const Element &element,
		int right,
		int top,
		bool inverted) const {
	using Status = Data::MessageStatus;
	const auto height = st::msgDateFont->height;
	const auto dimmed = inverted
		? st::msgDateImgFg->c
		: outColor(st::msgOutDateFg, &BubbleColors::date);
	const auto paint = [&](const style::icon &icon, QColor color) {
		icon.paint(
			p,
			right - icon.width(),
			top + (height - icon.height()) / 2,
			width(),
			color);
	};
	switch (element.data.status) {
	case Status::Sending: {
		const auto size = st::msgSendingSize;
		PaintSendingClock(
			p,
			QRect(right - size, top + (height - size) / 2, size, size),
			inverted
				? dimmed
				: outColor(st::historySendingOutIconFg, &BubbleColors::date));
	} break;
	case Status::Failed: {
		const auto size = st::msgSendingSize;
		PaintFailed(
			p,
			QRect(right - size, top + (height - size) / 2, size, size));
	} break;
	case Status::Sent:
		paint(st::historySentIcon, dimmed);
		break;
	case Status::Delivered:
		paint(st::historyDeliveredIcon, dimmed);
		break;
	case Status::Read:
		paint(st::historyReadIcon, inverted
			? dimmed
			: outColor(st::historyOutIconFg, &BubbleColors::read));
		break;
	}
}

} // namespace History
