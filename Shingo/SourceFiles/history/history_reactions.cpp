// This file is part of Shingo, a native Signal client.
#include "history/history_reactions.h"

#include "ui/emoji_config.h"
#include "ui/painter.h"
#include "ui/qt_object_factory.h"
#include "ui/widgets/menu/menu.h"
#include "ui/widgets/menu/menu_item_base.h"
#include "ui/widgets/popup_menu.h"

#include "styles/palette.h"
#include "styles/style_history.h"
#include "styles/style_widgets.h"

namespace History {
namespace {

class Strip final : public Ui::Menu::ItemBase {
public:
	Strip(
		not_null<Ui::PopupMenu*> menu,
		const QString &chosen,
		Fn<void(QString emoji)> picked);

	bool isEnabled() const override;
	not_null<QAction*> action() const override;

protected:
	int contentHeight() const override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	[[nodiscard]] QRect cell(int index) const;
	void paint(QPainter &p);

	const not_null<QAction*> _dummyAction;
	const style::Menu &_st;
	const QString _chosen;
	int _over = -1;

};

Strip::Strip(
	not_null<Ui::PopupMenu*> menu,
	const QString &chosen,
	Fn<void(QString emoji)> picked)
: ItemBase(menu->menu(), menu->menu()->st())
, _dummyAction(Ui::CreateChild<QAction>(menu->menu().get()))
, _st(menu->menu()->st())
, _chosen(chosen) {
	const auto count = int(DefaultReactions().size());
	setMinWidth(2 * st::historyReactionsStripPadding
		+ count * st::historyReactionsStripCell);
	fitToMenuWidth();
	setMouseTracking(true);
	paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(this);
		paint(p);
	}, lifetime());
	clicks(
	) | rpl::on_next([=] {
		if (_over >= 0) {
			picked(DefaultReactions()[_over]);
		}
	}, lifetime());
}

bool Strip::isEnabled() const {
	return true;
}

not_null<QAction*> Strip::action() const {
	return _dummyAction;
}

int Strip::contentHeight() const {
	return st::historyReactionsStripHeight;
}

QRect Strip::cell(int index) const {
	const auto size = st::historyReactionsStripCell;
	const auto count = int(DefaultReactions().size());
	const auto left = (width() - count * size) / 2;
	return QRect(
		left + index * size,
		(height() - size) / 2,
		size,
		size);
}

void Strip::mouseMoveEvent(QMouseEvent *e) {
	ItemBase::mouseMoveEvent(e);
	auto over = -1;
	for (auto i = 0, count = int(DefaultReactions().size()); i != count; ++i) {
		if (cell(i).contains(e->pos())) {
			over = i;
		}
	}
	if (_over != over) {
		_over = over;
		setCursor((_over >= 0) ? style::cur_pointer : style::cur_default);
		update();
	}
}

void Strip::leaveEventHook(QEvent *e) {
	_over = -1;
	update();
}

void Strip::paint(QPainter &p) {
	p.fillRect(rect(), _st.itemBg);
	const auto ratio = style::DevicePixelRatio();
	const auto size = Ui::Emoji::GetSizeLarge();
	const auto &list = DefaultReactions();
	for (auto i = 0, count = int(list.size()); i != count; ++i) {
		const auto rect = cell(i);
		const auto chosen = (list[i] == _chosen);
		if (chosen || i == _over) {
			auto hq = PainterHighQualityEnabler(p);
			p.setPen(Qt::NoPen);
			p.setBrush(chosen ? st::windowBgActive : _st.itemBgOver);
			if (chosen) {
				p.setOpacity(st::historyReactionsStripChosenOpacity);
			}
			p.drawEllipse(rect);
			p.setOpacity(1.);
		}
		if (const auto emoji = Ui::Emoji::Find(list[i])) {
			Ui::Emoji::Draw(
				p,
				emoji,
				size,
				rect.x() + (rect.width() - size / ratio) / 2,
				rect.y() + (rect.height() - size / ratio) / 2);
		}
	}
}

} // namespace

const std::vector<QString> &DefaultReactions() {
	static const auto result = std::vector<QString>{
		QString::fromUtf8("\xE2\x9D\xA4\xEF\xB8\x8F"), // Red heart.
		QString::fromUtf8("\xF0\x9F\x91\x8D"), // Thumbs up.
		QString::fromUtf8("\xF0\x9F\x91\x8E"), // Thumbs down.
		QString::fromUtf8("\xF0\x9F\x98\x82"), // Tears of joy.
		QString::fromUtf8("\xF0\x9F\x98\xAE"), // Open mouth.
		QString::fromUtf8("\xF0\x9F\x98\xA2"), // Crying.
	};
	return result;
}

base::unique_qptr<Ui::Menu::ItemBase> CreateReactionsStrip(
		not_null<Ui::PopupMenu*> menu,
		const QString &chosen,
		Fn<void(QString emoji)> picked) {
	return base::make_unique_q<Strip>(menu, chosen, std::move(picked));
}

} // namespace History
