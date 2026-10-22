// This file is part of Shingo, a native Signal client.
#include "history/history_list.h"

#include "core/core_service.h"
#include "ui/format.h"
#include "ui/painter.h"

#include <QtCore/QDate>
#include <QtGui/QPainterPath>
#include "styles/palette.h"
#include "styles/style_basic.h"
#include "styles/style_history.h"
#include "styles/style_widgets.h"

namespace History {
namespace {

constexpr auto kPageSize = 50;

// Consecutive messages from one author closer than this share a group:
// one tail, smaller inner corners, less space between them.
constexpr auto kAttachTimeout = uint64(15 * 60 * 1000);

[[nodiscard]] bool Attached(const Data::Message &a, const Data::Message &b) {
	return (a.author == b.author)
		&& (a.outgoing == b.outgoing)
		&& (b.sentAt >= a.sentAt)
		&& (b.sentAt - a.sentAt < kAttachTimeout)
		&& (Ui::TimestampDate(a.sentAt) == Ui::TimestampDate(b.sentAt));
}

[[nodiscard]] int StatusWidth() {
	return st::msgStatusSkip + st::historyReceivedIcon.width();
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

} // namespace

ListWidget::ListWidget(
	QWidget *parent,
	not_null<Core::Service*> service,
	const QString &conversationId)
: RpWidget(parent)
, _service(service)
, _conversationId(conversationId) {
	_service->messagesLoaded(
	) | rpl::filter([=](const Data::MessagesSlice &slice) {
		return (slice.conversationId == _conversationId);
	}) | rpl::on_next([=](Data::MessagesSlice &&slice) {
		applySlice(std::move(slice));
	}, lifetime());

	_service->messageAdded(
	) | rpl::filter([=](const Data::Message &message) {
		return (message.conversationId == _conversationId);
	}) | rpl::on_next([=](const Data::Message &message) {
		addMessage(message);
	}, lifetime());

	_service->messageUpdated(
	) | rpl::filter([=](const Data::Message &message) {
		return (message.conversationId == _conversationId);
	}) | rpl::on_next([=](const Data::Message &message) {
		updateMessage(message);
	}, lifetime());

	_loading = true;
	_service->loadMessages(_conversationId, std::nullopt, kPageSize);
}

rpl::producer<int> ListWidget::heightAddedAbove() const {
	return _heightAddedAbove.events();
}

rpl::producer<> ListWidget::incomingAdded() const {
	return _incomingAdded.events();
}

auto ListWidget::makeElement(const Data::Message &message) const -> Element {
	auto result = Element{
		.data = message,
		.text = Ui::Text::String(st::msgMinWidth),
		.time = Ui::FormatTime(message.sentAt),
	};
	result.text.setText(st::msgTextStyle, message.body);
	auto skip = st::msgDateSpace + st::msgDateFont->width(result.time);
	if (message.outgoing) {
		skip += StatusWidth();
	}
	result.text.updateSkipBlock(skip, st::msgDateFont->height);
	return result;
}

void ListWidget::applySlice(Data::MessagesSlice &&slice) {
	_loading = false;
	if (slice.messages.size() < kPageSize) {
		_loadedAll = true;
	}
	auto added = std::vector<Element>();
	for (const auto &message : slice.messages) {
		const auto known = ranges::any_of(_elements, [&](const Element &e) {
			return (e.data.id == message.id);
		});
		if (!known) {
			added.push_back(makeElement(message));
		}
	}
	if (added.empty()) {
		return;
	}
	const auto wasHeight = height();
	const auto prepend = slice.beforeId.has_value();
	_elements.insert(
		prepend ? begin(_elements) : end(_elements),
		std::make_move_iterator(begin(added)),
		std::make_move_iterator(end(added)));
	refreshGrouping();
	relayout();
	if (prepend) {
		_heightAddedAbove.fire(height() - wasHeight);
	}
}

void ListWidget::addMessage(const Data::Message &message) {
	const auto known = ranges::any_of(_elements, [&](const Element &e) {
		return (e.data.id == message.id);
	});
	if (known) {
		updateMessage(message);
		return;
	}
	const auto position = ranges::upper_bound(
		_elements,
		message.sentAt,
		ranges::less(),
		[](const Element &e) { return e.data.sentAt; });
	_elements.insert(position, makeElement(message));
	refreshGrouping();
	relayout();
	if (!message.outgoing) {
		_incomingAdded.fire({});
	}
}

void ListWidget::updateMessage(const Data::Message &message) {
	for (auto &element : _elements) {
		if (element.data.id == message.id) {
			const auto bodyChanged = (element.data.body != message.body);
			element.data = message;
			if (bodyChanged) {
				element = makeElement(message);
				refreshGrouping();
				relayout();
			} else {
				update(element.bubble.marginsAdded({ 0, 0, 0, st::msgShadow }));
			}
			return;
		}
	}
}

void ListWidget::refreshGrouping() {
	const auto count = int(_elements.size());
	for (auto i = 0; i != count; ++i) {
		auto &element = _elements[i];
		const auto previous = (i > 0) ? &_elements[i - 1] : nullptr;
		const auto next = (i + 1 < count) ? &_elements[i + 1] : nullptr;
		element.attachedTop = previous
			&& Attached(previous->data, element.data);
		element.attachedBottom = next && Attached(element.data, next->data);
		const auto newDay = !previous
			|| (Ui::TimestampDate(previous->data.sentAt)
				!= Ui::TimestampDate(element.data.sentAt));
		element.dayTitle = newDay
			? Ui::FormatDayTitle(element.data.sentAt)
			: QString();
	}
}

void ListWidget::relayout() {
	resizeToWidth(width());
	update();
}

int ListWidget::resizeGetHeight(int newWidth) {
	return layout(newWidth);
}

int ListWidget::layout(int width) {
	const auto &margin = st::msgMargin;
	const auto &padding = st::msgPadding;
	const auto available = std::max(
		width - margin.left() - margin.right(),
		padding.left() + padding.right() + 1);
	const auto bubbleMax = std::min(st::msgMaxWidth, available);
	const auto textMax = bubbleMax - padding.left() - padding.right();

	auto top = st::historyPadding.top();
	for (auto &element : _elements) {
		element.top = top;
		if (!element.dayTitle.isEmpty()) {
			top += DayHeight();
		}
		top += element.attachedTop ? st::msgMarginAttached : margin.top();
		const auto textWidth = std::min(element.text.maxWidth(), textMax);
		const auto textHeight = element.text.countHeight(textWidth);
		const auto bubbleWidth = textWidth + padding.left() + padding.right();
		const auto bubbleHeight = textHeight + padding.top() + padding.bottom();
		const auto left = element.data.outgoing
			? (width - margin.left() - bubbleWidth)
			: margin.left();
		element.bubble = QRect(left, top, bubbleWidth, bubbleHeight);
		top += bubbleHeight;
		if (!element.attachedBottom) {
			top += margin.bottom();
		}
		element.bottom = top;
	}
	return top + st::historyPadding.bottom();
}

void ListWidget::setVisibleTopBottom(int top, int bottom) {
	_visibleTop = top;
	if (top < st::historyLoadMoreThreshold) {
		loadOlder();
	}
}

void ListWidget::loadOlder() {
	if (_loading || _loadedAll || _elements.empty()) {
		return;
	}
	_loading = true;
	_service->loadMessages(
		_conversationId,
		_elements.front().data.id,
		kPageSize);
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
		if (!i->dayTitle.isEmpty()) {
			paintDay(p, i->dayTitle, i->top);
		}
		paintElement(p, *i);
	}
}

void ListWidget::paintDay(QPainter &p, const QString &title, int top) const {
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
		auto hq = PainterHighQualityEnabler(p);
		const auto radius = std::min(st::msgServiceRadius, pill.height() / 2);
		p.setPen(Qt::NoPen);
		p.setBrush(st::msgServiceBg);
		p.drawRoundedRect(pill, radius, radius);
	}
	p.setFont(font);
	p.setPen(st::msgServiceFg);
	p.drawText(
		pill.marginsRemoved(padding),
		title,
		QTextOption(Qt::AlignCenter));
}

void ListWidget::paintElement(Painter &p, const Element &element) const {
	const auto outgoing = element.data.outgoing;
	const auto bubble = element.bubble;
	const auto large = double(st::msgRadiusLarge);
	const auto small = double(st::msgRadiusSmall);
	const auto tail = !element.attachedBottom;
	const auto nearTop = element.attachedTop ? small : large;
	const auto nearBottom = element.attachedBottom ? small : tail ? 0. : large;
	const auto path = outgoing
		? BubblePath(bubble, large, nearTop, nearBottom, large)
		: BubblePath(bubble, nearTop, large, large, nearBottom);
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
	{
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(outgoing ? st::msgOutShadow : st::msgInShadow);
		p.drawPath(path.translated(0, st::msgShadow));
		if (tail) {
			tailShadow.paint(p, tailLeft, tailTop + st::msgShadow, width());
		}
		p.setBrush(outgoing ? st::msgOutBg : st::msgInBg);
		p.drawPath(path);
	}
	if (tail) {
		tailIcon.paint(p, tailLeft, tailTop, width());
	}

	const auto &padding = st::msgPadding;
	p.setPen(outgoing ? st::historyTextOutFg : st::historyTextInFg);
	element.text.drawLeft(
		p,
		bubble.x() + padding.left(),
		bubble.y() + padding.top(),
		bubble.width() - padding.left() - padding.right(),
		width());

	const auto dateTop = bubble.y()
		+ bubble.height()
		- st::msgDateBottom
		- st::msgDateFont->height;
	auto right = bubble.x() + bubble.width() - padding.right();
	if (outgoing) {
		paintStatus(p, element, right, dateTop);
		right -= StatusWidth();
	}
	p.setFont(st::msgDateFont);
	p.setPen(outgoing ? st::msgOutDateFg : st::msgInDateFg);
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
		int top) const {
	using Status = Data::MessageStatus;
	const auto height = st::msgDateFont->height;
	const auto &received = st::historyReceivedIcon;
	const auto iconTop = top + (height - received.height()) / 2;
	switch (element.data.status) {
	case Status::Sending: {
		const auto size = st::msgSendingSize;
		PaintSendingClock(
			p,
			QRect(right - size, top + (height - size) / 2, size, size),
			st::historySendingOutIconFg->c);
	} break;
	case Status::Failed: {
		const auto size = st::msgSendingSize;
		PaintFailed(
			p,
			QRect(right - size, top + (height - size) / 2, size, size));
	} break;
	case Status::Sent:
		st::historySentIcon.paint(
			p,
			right - st::historySentIcon.width(),
			iconTop,
			width(),
			st::msgOutDateFg->c);
		break;
	case Status::Delivered:
		received.paint(
			p,
			right - received.width(),
			iconTop,
			width(),
			st::msgOutDateFg->c);
		break;
	case Status::Read:
		received.paint(p, right - received.width(), iconTop, width());
		break;
	}
}

} // namespace History
