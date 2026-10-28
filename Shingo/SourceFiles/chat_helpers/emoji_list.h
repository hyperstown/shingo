// This file is part of Shingo, a native Signal client.
#pragma once

#include "ui/emoji_config.h"
#include "ui/rp_widget.h"

namespace Ui {
class CrossButton;
class InputField;
class ScrollArea;
} // namespace Ui

namespace ChatHelpers {

// The emoji picked lately, newest first; Telegram's usual ones before any.
[[nodiscard]] std::vector<EmojiPtr> RecentEmoji();
void AddRecentEmoji(EmojiPtr emoji);

// The skin tone picked before for an emoji that has them.
[[nodiscard]] EmojiPtr LookupEmojiVariant(EmojiPtr emoji);

class EmojiList;
class EmojiFooter;

// What Telegram's emoji panel shows: a search field, the recent emoji and
// then every emoji by category, and the categories to jump to under them.
class EmojiSelector final : public Ui::RpWidget {
public:
	explicit EmojiSelector(QWidget *parent);

	[[nodiscard]] rpl::producer<EmojiPtr> chosen() const;
	// Lays out the recent emoji again and clears the search.
	void showStarted();
	void hideFinished();
	// While a skin tone picker is open the panel stays.
	[[nodiscard]] bool preventAutoHide() const;

protected:
	void paintEvent(QPaintEvent *e) override;
	void resizeEvent(QResizeEvent *e) override;

private:
	void setupSearch();
	void updateActiveSection();
	void scrollToSection(int section);

	const not_null<Ui::RpWidget*> _search;
	const not_null<Ui::InputField*> _field;
	const not_null<Ui::CrossButton*> _cancel;
	const not_null<Ui::ScrollArea*> _scroll;
	const not_null<EmojiList*> _list;
	const not_null<EmojiFooter*> _footer;

};

} // namespace ChatHelpers
