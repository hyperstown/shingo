// This file is part of Shingo, a native Signal client.
#include "history/history_reactions.h"

#include "core/settings.h"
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

// How many reactions we used are kept.
constexpr auto kUsedReactionsLimit = 20;

class Strip final : public Ui::Menu::ItemBase {
public:
	Strip(
		not_null<Ui::PopupMenu*> menu,
		std::vector<QString> reactions,
		const QString &chosen,
		Fn<void(QString emoji)> picked,
		Fn<void(QPoint globalPosition)> more);

	bool isEnabled() const override;
	not_null<QAction*> action() const override;

protected:
	int contentHeight() const override;
	void mouseMoveEvent(QMouseEvent *e) override;
	void mousePressEvent(QMouseEvent *e) override;
	void leaveEventHook(QEvent *e) override;

private:
	[[nodiscard]] int count() const;
	void updateOver(QPoint position);
	[[nodiscard]] QRect cell(int index) const;
	// Our reaction when it isn't a quick one, shown last.
	[[nodiscard]] bool otherChosen() const;
	void paint(QPainter &p);
	void paintMore(QPainter &p, QRect rect, bool over);

	const not_null<QAction*> _dummyAction;
	const style::Menu &_st;
	const std::vector<QString> _reactions;
	const QString _chosen;
	int _over = -1;

};

Strip::Strip(
	not_null<Ui::PopupMenu*> menu,
	std::vector<QString> reactions,
	const QString &chosen,
	Fn<void(QString emoji)> picked,
	Fn<void(QPoint globalPosition)> more)
: ItemBase(menu->menu(), menu->menu()->st())
, _dummyAction(Ui::CreateChild<QAction>(menu->menu().get()))
, _st(menu->menu()->st())
, _reactions(std::move(reactions))
, _chosen(chosen) {
	setMinWidth(2 * st::historyReactionsStripPadding
		+ count() * st::historyReactionsStripCell);
	fitToMenuWidth();
	setMouseTracking(true);
	paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(this);
		paint(p);
	}, lifetime());
	clicks(
	) | rpl::on_next([=] {
		if (_over < 0) {
			return;
		} else if (_over < int(_reactions.size())) {
			picked(_reactions[_over]);
		} else if (otherChosen()) {
			picked(_chosen);
		} else {
			more(mapToGlobal(QPoint()));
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

int Strip::count() const {
	return int(_reactions.size()) + 1;
}

bool Strip::otherChosen() const {
	return !_chosen.isEmpty() && !ranges::contains(_reactions, _chosen);
}

QRect Strip::cell(int index) const {
	const auto size = st::historyReactionsStripCell;
	const auto left = (width() - count() * size) / 2;
	return QRect(
		left + index * size,
		(height() - size) / 2,
		size,
		size);
}

void Strip::mouseMoveEvent(QMouseEvent *e) {
	ItemBase::mouseMoveEvent(e);
	updateOver(e->pos());
}

void Strip::mousePressEvent(QMouseEvent *e) {
	updateOver(e->pos());
	ItemBase::mousePressEvent(e);
}

void Strip::updateOver(QPoint position) {
	auto over = -1;
	for (auto i = 0; i != count(); ++i) {
		if (cell(i).contains(position)) {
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
	const auto other = otherChosen();
	for (auto i = 0; i != count(); ++i) {
		const auto rect = cell(i);
		const auto last = (i == int(_reactions.size()));
		if (last && !other) {
			paintMore(p, rect, i == _over);
			continue;
		}
		const auto &emoji = last ? _chosen : _reactions[i];
		const auto chosen = (emoji == _chosen);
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
		if (const auto found = Ui::Emoji::Find(emoji)) {
			Ui::Emoji::Draw(
				p,
				found,
				size,
				rect.x() + (rect.width() - size / ratio) / 2,
				rect.y() + (rect.height() - size / ratio) / 2);
		}
	}
}

void Strip::paintMore(QPainter &p, QRect rect, bool over) {
	auto hq = PainterHighQualityEnabler(p);
	const auto inset = st::historyReactionsMoreInset;
	p.setPen(Qt::NoPen);
	p.setBrush(over ? _st.itemBgOver : st::windowBgOver);
	p.drawEllipse(rect.marginsRemoved({ inset, inset, inset, inset }));
	const auto dot = st::historyReactionsMoreDot;
	const auto skip = st::historyReactionsMoreDotSkip;
	const auto left = rect.x() + (rect.width() - 3 * dot - 2 * skip) / 2.;
	const auto top = rect.y() + (rect.height() - dot) / 2.;
	p.setBrush(st::menuIconFg);
	for (auto i = 0; i != 3; ++i) {
		p.drawEllipse(QRectF(left + i * (dot + skip), top, dot, dot));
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

std::vector<QString> QuickReactions(const std::vector<QString> &preferred) {
	const auto valid = [](const QString &emoji) {
		auto length = 0;
		return Ui::Emoji::Find(emoji, &length) && (length == emoji.size());
	};
	auto signal = DefaultReactions();
	for (auto i = 0, count = int(signal.size()); i != count; ++i) {
		if (i < int(preferred.size()) && valid(preferred[i])) {
			signal[i] = preferred[i];
		}
	}
	if (!Core::RecentReactionsSetting()) {
		return signal;
	}
	const auto count = int(signal.size());
	auto result = std::vector<QString>();
	const auto add = [&](const QString &emoji) {
		if (int(result.size()) < count
			&& valid(emoji)
			&& !ranges::contains(result, emoji)) {
			result.push_back(emoji);
		}
	};
	for (const auto &emoji : Core::UsedReactionsSetting()) {
		add(emoji);
	}
	for (const auto &emoji : signal) {
		add(emoji);
	}
	return result;
}

void RememberReaction(const QString &emoji) {
	auto list = QStringList{ emoji };
	for (const auto &used : Core::UsedReactionsSetting()) {
		if (used != emoji && list.size() < kUsedReactionsLimit) {
			list.push_back(used);
		}
	}
	Core::SetUsedReactionsSetting(list);
}

base::unique_qptr<Ui::Menu::ItemBase> CreateReactionsStrip(
		not_null<Ui::PopupMenu*> menu,
		std::vector<QString> reactions,
		const QString &chosen,
		Fn<void(QString emoji)> picked,
		Fn<void(QPoint globalPosition)> more) {
	return base::make_unique_q<Strip>(
		menu,
		std::move(reactions),
		chosen,
		std::move(picked),
		std::move(more));
}

} // namespace History
