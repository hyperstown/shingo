// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/rp_widget.h"
#include "ui/widgets/shadow.h"

namespace Data {
class Session;
} // namespace Data

namespace Ui {
class InputField;
class ScrollArea;
} // namespace Ui

namespace History {

// Signal-Desktop's mention completion (ts/quill/mentions/completion.dom.tsx)
// looking like Telegram's FieldAutocomplete: typing "@" in a group lists
// its members whose name starts with what follows, on a card floating over
// the composer's, and choosing one puts the mention in the field.
class MentionsPanel final : public Ui::RpWidget {
public:
	MentionsPanel(
		QWidget *parent,
		not_null<Data::Session*> session,
		not_null<Ui::InputField*> field);

	// Who can be mentioned; none outside groups.
	void setMembers(std::vector<QString> members);
	// Where its card sits: over `bottom`, from `left` and `width` wide,
	// growing up; its shadow goes around it.
	void moveToBottom(int bottom, int left, int width);

protected:
	void paintEvent(QPaintEvent *e) override;

private:
	class Inner;

	void refresh();
	void select(int index);
	void choose(int index);
	[[nodiscard]] bool handleKey(not_null<QKeyEvent*> e);
	void updateHeight();

	const not_null<Data::Session*> _session;
	const not_null<Ui::InputField*> _field;
	const not_null<Ui::ScrollArea*> _scroll;
	const not_null<Inner*> _inner;
	std::vector<QString> _members;
	std::vector<QString> _shown;
	int _selected = 0;
	// Where the "@" was when Escape closed the list, until another.
	int _dismissedAt = -1;
	int _bottom = 0;
	int _left = 0;
	int _cardWidth = 0;
	Ui::BoxShadow _shadow;

};

} // namespace History
