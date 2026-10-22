// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"
#include "ui/rp_widget.h"
#include "ui/text/text.h"

namespace Core {
class Service;
} // namespace Core

namespace History {

// The messages of one conversation, laid out as bubbles.
class ListWidget final : public Ui::RpWidget {
public:
	ListWidget(
		QWidget *parent,
		not_null<Core::Service*> service,
		const QString &conversationId);

	void setVisibleTopBottom(int top, int bottom);

	// Fired with the added height when older messages were inserted above,
	// so the scroll can keep the visible messages in place.
	[[nodiscard]] rpl::producer<int> heightAddedAbove() const;
	[[nodiscard]] rpl::producer<> incomingAdded() const;

protected:
	int resizeGetHeight(int newWidth) override;
	void paintEvent(QPaintEvent *e) override;

private:
	struct Element {
		Data::Message data;
		Ui::Text::String text;
		QString time;
		QString dayTitle;
		bool attachedTop = false;
		bool attachedBottom = false;
		int top = 0;
		int bottom = 0;
		QRect bubble;
	};

	[[nodiscard]] Element makeElement(const Data::Message &message) const;
	void applySlice(Data::MessagesSlice &&slice);
	void addMessage(const Data::Message &message);
	void updateMessage(const Data::Message &message);
	void refreshGrouping();
	void relayout();
	[[nodiscard]] int layout(int width);
	void loadOlder();

	void paintDay(QPainter &p, const QString &title, int top) const;
	void paintElement(Painter &p, const Element &element) const;
	void paintStatus(QPainter &p, const Element &element, int right, int top) const;

	const not_null<Core::Service*> _service;
	const QString _conversationId;
	std::vector<Element> _elements;
	bool _loading = false;
	bool _loadedAll = false;
	int _visibleTop = 0;
	rpl::event_stream<int> _heightAddedAbove;
	rpl::event_stream<> _incomingAdded;

};

} // namespace History
