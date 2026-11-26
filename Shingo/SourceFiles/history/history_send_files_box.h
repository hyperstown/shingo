// This file is part of Shingo, a native Signal client.
#pragma once

#include "data/data_types.h"
#include "ui/text/text_entity.h"

namespace Ui {
class GenericBox;
} // namespace Ui

namespace History {

struct SendFilesOptions {
	std::vector<Data::OutgoingFile> files;
	bool highQuality = false;
	bool viewOnce = false;
};

struct SendFilesDescriptor {
	std::vector<Data::OutgoingFile> files;
	TextWithTags caption;
	// Not when replying: Signal-Desktop's isViewOnceEligible.
	bool canViewOnce = false;
	// The caption as the box closes, for the composer to keep.
	Fn<void(TextWithTags)> keepCaption;
	Fn<void(SendFilesOptions)> send;
};

// Files about to be sent, pasted, dropped or chosen, to confirm first,
// with what Signal-Desktop lets a message carry: up to 32 photos and
// videos or one other file. Photos show as a preview, with buttons to
// edit or remove each; other files as they show in the chat. The caption
// is the composer's text, and photos go at standard or high quality; one
// photo or video can go to be opened once, without a caption.
void SendFilesBox(
	not_null<Ui::GenericBox*> box,
	SendFilesDescriptor descriptor);

} // namespace History
