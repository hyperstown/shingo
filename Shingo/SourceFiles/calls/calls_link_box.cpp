// This file is part of Shingo, a native Signal client.
// Mirrors Telegram Desktop's ShowConferenceCallLinkBox and
// ConferenceCallJoinConfirm (calls/group/calls_group_common.cpp).
#include "calls/calls_link_box.h"

#include "calls/calls_group_call.h"
#include "calls/calls_instance.h"
#include "core/core_service.h"
#include "data/data_session.h"
#include "history/history_forward_box.h"
#include "ui/layers/generic_box.h"
#include "ui/painter.h"
#include "ui/pill_button.h"
#include "ui/qt_object_factory.h"
#include "ui/text/text_utilities.h"
#include "ui/widgets/buttons.h"
#include "ui/widgets/fields/input_field.h"
#include "ui/widgets/labels.h"
#include "ui/widgets/popup_menu.h"
#include "styles/palette.h"
#include "styles/style_calls.h"
#include "styles/style_layers.h"

#include <QtGui/QClipboard>
#include <QtGui/QGuiApplication>

namespace Calls {
namespace {

constexpr auto kStatusOk = 200;

// Signal-Desktop's CallLinkNameMaxLength.
constexpr auto kNameLimit = 32;

[[nodiscard]] bool Approval(const Data::CallLink &link) {
	return (link.restrictions == u"admin_approval"_q);
}

[[nodiscard]] QString AboutText(const Data::CallLink &link) {
	if (link.revoked) {
		return u"This link is no longer active."_q;
	} else if (!Approval(link)) {
		return u"Anyone with this link can join the call."_q;
	} else if (!link.adminKey.isEmpty()) {
		return u"Anyone with this link can ask to join the call, "
			"and you let them in."_q;
	}
	return u"Anyone with this link can ask to join the call."_q;
}

[[nodiscard]] object_ptr<Ui::RpWidget> MakeRoundLogo(
		not_null<QWidget*> parent) {
	const auto outer = st::callLinkLogo.size().grownBy(
		st::callLinkLogoPadding);
	auto result = object_ptr<Ui::RpWidget>(parent);
	const auto logo = result.data();
	logo->resize(logo->width(), outer.height());
	logo->paintRequest(
	) | rpl::on_next([=] {
		if (logo->width() < outer.width()) {
			return;
		}
		auto p = QPainter(logo);
		auto hq = PainterHighQualityEnabler(p);
		const auto rect = QRect(
			QPoint((logo->width() - outer.width()) / 2, 0),
			outer);
		p.setBrush(st::windowBgActive);
		p.setPen(Qt::NoPen);
		p.drawEllipse(rect);
		st::callLinkLogo.paintInCenter(p, rect);
	}, logo->lifetime());
	return result;
}

// The link in a rounded field, copied when clicked, like Telegram's
// MakeLinkLabel.
[[nodiscard]] object_ptr<Ui::AbstractButton> MakeLinkLabel(
		not_null<QWidget*> parent,
		const QString &link) {
	const auto text = QString(link).remove(u"https://"_q);
	auto result = object_ptr<Ui::AbstractButton>(parent);
	const auto raw = result.data();
	raw->resize(raw->width(), st::callLinkPreviewHeight);
	raw->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(raw);
		auto hq = PainterHighQualityEnabler(p);
		p.setPen(Qt::NoPen);
		p.setBrush(st::windowBgOver);
		const auto radius = st::roundRadiusLarge;
		p.drawRoundedRect(raw->rect(), radius, radius);
		const auto &font = st::callLinkPreviewStyle.font;
		const auto skip = st::callLinkPreviewSkip;
		const auto available = raw->width() - 2 * skip;
		p.setPen(st::windowFg);
		p.setFont(font);
		p.drawText(
			QRect(skip, st::callLinkPreviewTextTop, available, font->height),
			style::al_top,
			font->elided(text, available));
	}, raw->lifetime());
	return result;
}

void EditNameBox(
		not_null<Ui::GenericBox*> box,
		not_null<Instance*> calls,
		Data::CallLink link) {
	box->setTitle(rpl::single(u"Call Name"_q));
	box->setWidth(st::boxWideWidth);
	const auto field = box->addRow(
		object_ptr<Ui::InputField>(
			box,
			st::defaultInputField,
			rpl::single(u"Call name"_q),
			link.name),
		st::callLinkNamePadding);
	field->setMaxLength(kNameLimit);
	const auto save = [=] {
		const auto weak = QPointer<Ui::GenericBox>(box.get());
		calls->updateCallLink(
			link,
			field->getLastText().trimmed(),
			std::nullopt,
			[=](Instance::LinkResult result) {
				if (const auto strong = weak.data()) {
					if (result.status == kStatusOk) {
						strong->closeBox();
					} else {
						strong->showToast(u"Couldn't rename the call."_q);
					}
				}
			});
	};
	field->submits(
	) | rpl::on_next(save, field->lifetime());
	box->setFocusCallback([=] {
		field->setFocusFast();
	});
	box->addButton(rpl::single(u"Save"_q), save);
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

void DeleteLinkBox(
		not_null<Ui::GenericBox*> box,
		not_null<Instance*> calls,
		Data::CallLink link,
		Fn<void()> deleted) {
	const auto admin = !link.adminKey.isEmpty();
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			(admin
				? u"Delete this call link? Nobody will be able to join "
					"the call with it anymore."_q
				: u"Remove this call link from your list of calls?"_q),
			st::boxLabel),
		st::boxPadding);
	box->addButton(rpl::single(admin ? u"Delete"_q : u"Remove"_q), [=] {
		const auto weak = QPointer<Ui::GenericBox>(box.get());
		calls->deleteCallLink(link, [=](bool done) {
			if (const auto strong = weak.data()) {
				if (done) {
					deleted();
					strong->closeBox();
				} else {
					strong->showToast(u"Couldn't delete the call link."_q);
				}
			}
		});
	}, st::attentionBoxButton);
	box->addButton(rpl::single(u"Cancel"_q), [=] {
		box->closeBox();
	});
}

} // namespace

void CallLinkBox(
		not_null<Ui::GenericBox*> box,
		not_null<Data::Session*> session,
		not_null<Instance*> calls,
		Data::CallLink link,
		bool created) {
	struct State {
		rpl::variable<Data::CallLink> link;
		base::unique_qptr<Ui::PopupMenu> menu;
	};
	const auto state = box->lifetime().make_state<State>(State{
		.link = link,
	});
	calls->callLinksChanges(
	) | rpl::on_next([=] {
		if (const auto known = calls->callLink(link.roomId)) {
			state->link = *known;
		}
	}, box->lifetime());
	const auto url = Instance::CallLinkUrl(link);
	const auto admin = !link.adminKey.isEmpty();

	box->setStyle(created ? st::callLinkBoxCreated : st::callLinkBox);
	box->setWidth(st::boxWideWidth);
	box->setNoContentMargin(true);
	const auto close = box->addTopButton(st::boxTitleClose, [=] {
		box->closeBox();
	});
	const auto toggle = Ui::CreateChild<Ui::IconButton>(
		close->parentWidget(),
		st::boxTitleMenu);
	toggle->setClickedCallback([=] {
		state->menu = base::make_unique_q<Ui::PopupMenu>(
			toggle,
			st::popupMenuWithIcons);
		if (admin) {
			state->menu->addAction(u"Edit Name"_q, [=] {
				box->getDelegate()->show(Box(
					EditNameBox,
					calls,
					state->link.current()));
			}, &st::callLinkMenuIconEdit);
		}
		const auto weak = QPointer<Ui::GenericBox>(box.get());
		state->menu->addAction(
			admin ? u"Delete Link"_q : u"Remove"_q,
			[=] {
				box->getDelegate()->show(Box(
					DeleteLinkBox,
					calls,
					state->link.current(),
					[=] {
						if (const auto strong = weak.data()) {
							strong->closeBox();
						}
					}));
			},
			&st::callLinkMenuIconDelete);
		state->menu->popup(QCursor::pos());
	});
	close->geometryValue(
	) | rpl::on_next([=](QRect geometry) {
		toggle->moveToLeft(geometry.x() - toggle->width(), geometry.y());
	}, close->lifetime());

	box->addRow(
		MakeRoundLogo(box),
		st::boxRowPadding + st::callLinkHeaderIconPadding);
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			state->link.value() | rpl::map(CallLinkTitle),
			st::boxTitle),
		st::boxRowPadding + st::callLinkTitlePadding,
		style::al_top);
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			state->link.value() | rpl::map(AboutText),
			st::callLinkCenteredText),
		st::boxRowPadding,
		style::al_top
	)->setTryMakeSimilarLines(true);

	const auto copyCallback = [=] {
		QGuiApplication::clipboard()->setText(url);
		box->showToast(u"Link copied to clipboard."_q);
	};
	const auto shareCallback = [=] {
		const auto weak = QPointer<Ui::GenericBox>(box.get());
		box->getDelegate()->show(Box(
			History::ForwardBox,
			session,
			[=](const QString &conversationId) {
				session->service()->sendText(
					conversationId,
					Data::FormattedText{ .body = url });
				if (const auto strong = weak.data()) {
					strong->showToast(u"Sent to %1"_q.arg(
						session->name(conversationId)));
				}
			}));
	};
	const auto preview = box->addRow(
		MakeLinkLabel(box, url),
		st::callLinkPreviewPadding);
	preview->setClickedCallback(copyCallback);

	if (admin) {
		const auto approve = box->addRow(
			object_ptr<Ui::PillButton>(
				box,
				rpl::single(u"Approve new members"_q),
				st::callLinkSettingsToggle),
			st::callLinkSettingsPadding);
		approve->toggleOn(rpl::single(Approval(link)));
		approve->toggledChanges(
		) | rpl::filter([=](bool approval) {
			return (approval != Approval(state->link.current()));
		}) | rpl::on_next([=](bool approval) {
			const auto weak = QPointer<Ui::GenericBox>(box.get());
			calls->updateCallLink(
				state->link.current(),
				std::nullopt,
				approval,
				[=](Instance::LinkResult result) {
					if (result.status != kStatusOk) {
						if (const auto strong = weak.data()) {
							strong->showToast(
								u"Couldn't change who may join."_q);
						}
					}
				});
		}, approve->lifetime());
	}

	const auto share = box->addButton(
		rpl::single(u"Share"_q),
		shareCallback,
		st::callLinkShareButton);
	const auto copy = box->addButton(
		rpl::single(u"Copy"_q),
		copyCallback,
		st::callLinkCopyButton);
	rpl::combine(
		box->widthValue(),
		copy->widthValue(),
		share->widthValue()
	) | rpl::on_next([=] {
		const auto width = st::boxWideWidth;
		const auto padding = st::callLinkBox.buttonPadding;
		const auto available = width - 2 * padding.right();
		const auto buttonWidth = (available - padding.left()) / 2;
		copy->resizeToWidth(buttonWidth);
		share->resizeToWidth(buttonWidth);
		copy->moveToLeft(padding.right(), copy->y(), width);
		share->moveToRight(padding.right(), share->y(), width);
	}, box->lifetime());

	const auto sep = Ui::CreateChild<Ui::FlatLabel>(
		copy->parentWidget(),
		rpl::single(u"or"_q),
		st::callLinkFooterOr);
	sep->paintRequest(
	) | rpl::on_next([=] {
		auto p = QPainter(sep);
		const auto text = sep->textMaxWidth();
		const auto white = (sep->width() - 2 * text) / 2;
		const auto line = st::lineWidth;
		const auto top = st::callLinkFooterOrLineTop;
		const auto fg = st::windowSubTextFg->b;
		p.setOpacity(0.4);
		p.fillRect(0, top, white, line, fg);
		p.fillRect(sep->width() - white, top, white, line, fg);
	}, sep->lifetime());
	const auto join = Ui::Text::Link(u"Join call ›"_q);
	const auto footer = Ui::CreateChild<Ui::FlatLabel>(
		copy->parentWidget(),
		rpl::single(created
			? TextWithEntities{
				u"Be the first to join the call and invite people "
					"from there. "_q,
			}.append(join)
			: join),
		st::callLinkCenteredText);
	footer->setTryMakeSimilarLines(true);
	footer->setClickHandlerFilter([=](const auto &...) {
		calls->joinCallLink(state->link.current());
		box->closeBox();
		return false;
	});
	copy->geometryValue(
	) | rpl::on_next([=](QRect geometry) {
		const auto width = st::boxWideWidth
			- st::boxRowPadding.left()
			- st::boxRowPadding.right();
		footer->resizeToWidth(width);
		const auto top = geometry.y()
			+ geometry.height()
			+ st::callLinkFooterOrTop;
		sep->resizeToWidth(width / 2);
		sep->move(
			st::boxRowPadding.left() + (width - sep->width()) / 2,
			top);
		footer->moveToLeft(
			st::boxRowPadding.left(),
			top + sep->height() + st::callLinkFooterOrSkip);
	}, footer->lifetime());
}

void JoinCallLinkBox(
		not_null<Ui::GenericBox*> box,
		not_null<Instance*> calls,
		Data::CallLink link) {
	box->setStyle(st::callLinkJoinBox);
	box->setWidth(st::boxWideWidth);
	box->setNoContentMargin(true);
	box->addTopButton(st::boxTitleClose, [=] {
		box->closeBox();
	});
	box->addRow(
		MakeRoundLogo(box),
		st::boxRowPadding + st::callLinkHeaderIconPadding);
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			CallLinkTitle(link),
			st::boxTitle),
		st::boxRowPadding + st::callLinkTitlePadding,
		style::al_top);
	box->addRow(
		object_ptr<Ui::FlatLabel>(
			box,
			(Approval(link)
				? u"You are invited to join a Signal call. Its admin "
					"lets you in."_q
				: u"You are invited to join a Signal call."_q),
			st::callLinkCenteredText),
		st::boxRowPadding,
		style::al_top
	)->setTryMakeSimilarLines(true);
	box->addButton(rpl::single(u"Join Call"_q), [=] {
		calls->joinCallLink(link);
		box->closeBox();
	});
}

void OpenCallLink(
		not_null<Data::Session*> session,
		not_null<Instance*> calls,
		const QString &url,
		Fn<void(object_ptr<Ui::BoxContent>)> showBox,
		Fn<void(QString)> showToast) {
	const auto link = Instance::ParseCallLink(url);
	if (!link) {
		showToast(u"This call link isn't valid."_q);
		return;
	}
	calls->readCallLink(*link, [=](Instance::LinkResult result) {
		if (!result.status) {
			showToast(u"Couldn't open the call link."_q);
		} else if (result.status != kStatusOk || result.link.revoked) {
			showToast(u"This call link is no longer valid."_q);
		} else if (const auto ours = calls->callLink(result.link.roomId)) {
			auto known = result.link;
			known.adminKey = ours->adminKey;
			showBox(Box(CallLinkBox, session, calls, known, false));
		} else {
			showBox(Box(JoinCallLinkBox, calls, result.link));
		}
	});
}

} // namespace Calls
