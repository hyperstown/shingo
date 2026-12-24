# How Shingo works

Notes on the subsystems and the Signal-Desktop code each one follows. Read
the part you're changing first, and keep it current. Build rules and traps
are in `AGENTS.md`.

## Starting

One Shingo runs for a data folder, like Telegram Desktop's `Sandbox`
(`core/single_instance.h`): another start asks it, over a local socket
named after the folder, to show its window, and quits. One that's quitting
closes the socket once its data is closed, and the new one goes on. A link
the start was for, from a browser, goes along.

The database's key (`database_key.rs`, Desktop's `getSQLKey`) is in the
system's keychain, which Shingo asks to be unlocked, or made if there is
none, like libsecret. When that fails the first time, the key stays in
`key.json`, and later starts move it: one copies it to the keychain, the
next takes it out of the file if it finds the copy, as without the key
everything is lost.

## Linking

- `provisioning.rs` shows the code and gets the account from the phone,
  `account.rs` registers this device with it, and then the phone's
  messages come in (`transfer.rs`), if it sends them.
- Connecting (`connection.rs`) tells the server's final answers from
  trouble that passes, like Desktop's `SocketManager`: once Signal
  doesn't take this version anymore, it stops; when something else
  connects as this device, it waits a minute.
- When this device isn't linked anymore, the chats stay to be read, and
  all that made it a device goes (`unlinking.rs`, Desktop's
  `unlinkAndDisconnect`): keys, sessions, what waits to be sent and most
  settings. A new table goes in one of the lists there.
- Linked again to the same account (`Former`), the chats go on, unless
  the phone's messages are to replace them (`Intro::RelinkBox`, Desktop's
  `MaybeTransferModal`). Nothing here changes before the phone scanned
  the code.

## Sending

- `Core::write` stores what the user writes in the order they sent it, and
  before quitting what's left of it.
- What the user writes waits in `outbox` (`outbox.rs`, Signal-Desktop's
  `conversationJobQueue` and `sendNormalMessage`): stored with what to
  send, shown as sending, and sent once we're connected, after the ones
  before it in its chat. A try that fails is repeated for a day, also
  after a restart, waiting longer each time or as long as the server
  says (`Retry-After`); only 400 and 508 end it. A message that was given
  up keeps its row, so "Send again" can queue it anew. It's sent, and its
  countdown starts, when it reached someone; members it didn't reach and
  our other devices are in `undelivered` and get it the same way.
- We send only to the identity key we know (`is_trusted_identity`,
  Desktop's `isTrustedForSending`). One that turns out changed as we send
  is kept as unapproved (`identities.approval`) and what waits for it is
  held (`held`) until the user answers `Info::SafetyChangedBox`: sending
  anyway or verifying releases it, closing the box gives it up.
- When the server wants a captcha first (428, `challenge.rs`, Desktop's
  `ts/challenge.dom.ts`), what it turned down is held too, until the
  captcha is solved or as long as the server says. The user is asked
  (`Window::CaptchaBox`) for what they send, not for receipts and the
  like, and again at the next start or when they write where messages
  wait. The page they solve it on leads back with a `signalcaptcha://`
  link, which our launcher entry takes from then on
  (`Window::HandleLinks`).
- Those we blocked get nothing from us, in groups neither
  (`Store::without_blocked`, Desktop's `getValidRecipients`).
- Reactions, edits, deletes for everyone, votes and the like are tried
  once and fail when they reach nobody; Desktop queues those too.
- What our other devices should do like this one waits the same way
  (`device_sync.rs`, `Store::queue_content`, Desktop's
  `singleProtoJobQueue`): blocks and answered message requests, deleted
  messages and chats, verified keys, calls, call links and a new profile.
  So do our profile key for someone we accept or call, and null messages.
- Messages to others go sealed (`sealed_sender.rs`): over an
  unauthenticated connection `Outgoing` keeps, with our sender
  certificate and the recipient's access key from their profile key.
  The server turning one down marks them `sealed_sender` disabled and
  the message goes again unsealed; messages to our own devices are never
  sealed.
- Group messages (`Outgoing::send_to_group`, Signal-Desktop's
  `sendToGroup.preload.ts`) go with our sender key in one sealed
  multi-recipient message to members with group send endorsements
  (`group_send.rs`, kept from each group fetch and fetched again when
  they run out), after a SenderKeyDistributionMessage to devices that
  lack it (`sender_key_devices`); everyone else, or everyone when that
  fails, gets 1:1 messages, sealed with the member's endorsement when
  there's no access key.
- Data messages are kept two weeks in `send_log` (`send_log.rs`,
  Signal-Desktop's sendLog) and marked resendable: a retry request
  (DecryptionErrorMessage, `Receiver::handle_retry_request`) makes the
  device get our sender key again, closes the session if it's the one
  that broke, and sends the message to that person again through
  `undelivered`, or an empty one when we no longer have it.
- Files go through a box first (`history_send_files_box.cpp`), with
  what Signal-Desktop's processAttachment lets a message carry: up to 32
  photos and videos, or one other file. Photos are re-encoded only when
  sent (`Media::PrepareFiles`), like its scaleImageToLevel at its
  standard level or the high one ("Send photos in high quality", or the
  box's choice), so the editor (`editor/photo_editor.cpp`, its
  MediaEditor without stickers: crop, rotate, flip, draw, text) changes
  the original. One photo or video can go view-once, without a caption
  or quote: `is_view_once`, and ours are erased once sent, as its
  sendNormalMessage does.
- `https.rs` follows Desktop's `_outerAjax`: a 30 s timeout, requests
  that got no answer tried three times a second apart, and a storage
  service 403 trusted only with `x-signal-timestamp` on it.

## Receiving

- Envelopes that arrive together (up to 30, Signal-Desktop's
  decryptAndCacheBatch) are processed in one transaction
  (`Receiver::process_batch`, `Store::in_transaction`) holding the
  protocol lock, and acked once it's committed. Notifications wait until
  the server's queue is empty, then only the newest one shows
  (`window_notifications.cpp`, Desktop's
  `pauseQueuesAndNotificationsOnSocketConnect`).
- What decrypts is kept in `unprocessed` (`unprocessed.rs`, Desktop's
  table of that name) with the session state it moved, and forgotten
  once handled; one that couldn't be, or that failed to decrypt for a
  database error, is tried again at the next start, up to 10 times or 45
  days (`Receiver::retry_unprocessed`, Desktop's queueAllCached).
- A message that doesn't decrypt is asked for again
  (`decryption_errors.rs`, Desktop's `handleRetry` and
  `retryPlaceholders`), a moment later and once the server's queue is
  empty, up to five times. One that can be sent again and hasn't come
  after an hour gets the notice "A message from … couldn't be
  delivered", one whose sender didn't say what it was gets it at once.
  When asking fails for good, the session is started anew.
- Messages are in the order they came, by their ids, as in Desktop by
  `received_at` (`incrementMessageCounter`): one that was long on its way
  is among the newest, not above them where nobody would see it. Paging,
  reading up to a message, deleting a chat up to one and the chat list's
  last message all go by it. One that doesn't decrypt keeps the next id
  (`messages.rs` `keep_place`) and gets it when it comes again, unless
  what's after it was read by then (`place_is_free`, the `wasOpened` of
  Desktop's `retryPlaceholders`).
- Content that wasn't encrypted (a `PlaintextContent` envelope, or sealed
  sender's plaintext) is dropped unless it's a retry request, and sender
  keys come only from encrypted content, as Desktop's `wasEncrypted`.
- Catching up brings thousands of messages, so nothing is redone for
  each: a batch's chats get one `conversation_updated` each, after their
  messages (`Receiver::changed_conversations`), and the UI handles a
  batch of events before it sorts the chat list, lays out the open chat
  from its first new message or reloads the info, which waits while
  hidden (`Service::handlingEvents`, `eventsHandled`, `afterEvents`).
  Meanwhile the chat list's corner counts the new messages
  (`catching_up`), and the log says `caught up: N envelopes in X ms`,
  like Desktop's "App loaded - messages: N". `SHINGO_FAKE_BACKLOG`
  replays one offline to time it.
- Others name an edited message by the version they saw, mostly the
  newest, so it's found by any of them (`messages.rs` `sent_message`,
  Desktop's `getMessagesBySentAt`), and what we send names the newest
  (`version_sent_at`, its `getMessageSentTimestamp`). Each version is
  read and receipted on its own: `messages.edit_unread` for theirs, and
  the receipts of ours start over with an edit.
- What changes a message can come before it. An edit, delete, reaction,
  vote or view-once open then waits in `early_changes`
  (`early_changes.rs`) for up to 45 days, what our other devices read or
  deleted for two, and receipts for what our phone sent in
  `early_receipts`, and they apply when the message or that version of it
  is stored, before it shows (`Receiver::new_message_events`, Desktop's
  `modifyTargetMessage`). Pins don't wait there either.
- Receipts and what we tell our other devices we read, played or opened
  wait in `receipts_to_send` (`receipts.rs`, Desktop's
  `conversationJobQueue/sendReceipts` and `readSyncJobQueue`): queued with
  what they're about, sent in batches of up to 100 once we're connected,
  and tried for a day. Delivery receipts are for sealed messages in
  accepted chats and wait until the server's queue is empty; read and
  viewed ones need the account's setting. Someone whose key changed gets
  none until it's approved.
- What another device read, with everything before it in the chat, counts
  down from when it was read (`Store::read_elsewhere`, Desktop's
  `ReadSyncs`), and moves back a countdown we started later.
- Reactions someone else makes are unread until their chat is read
  (`reactions.unread`, Desktop's `ReactionReadStatus`). One to a message
  of ours notifies like a message (`Event::Reacted`), and reading the
  chat tells our other devices the messages reacted to were read, so the
  phone stops notifying about them (`Store::mark_read`, Desktop's
  `markConversationRead`).
- Message requests: whether a chat is accepted is `accepted_sql` in
  `messages.rs` (Signal-Desktop's `isConversationAccepted`; calls use
  `trusted_sql`). Until then the chat shows Block / Delete / Accept
  instead of a composer, notifications offer no reply, and we send no
  read receipts or typing there. Files and photos from there wait
  (`AttachmentState::Held`, `avatar_waits`), as in Signal-Desktop's
  `queueAttachmentDownloads.preload.ts`. However a chat is accepted,
  `Wanted::accepted` downloads them; accepting here also sends read
  receipts for what was read before.
- Others' profiles are fetched like Signal-Desktop's `doGetProfile`
  (`Shared::fetch_profile`): sealed with their access key, versioned;
  refused, sealed sender to them stops and the last key their profile
  decrypted with (`last_profile_key`) or none asks signed in. A profile
  that isn't found or a name that doesn't decrypt never clears the name
  we had; the identity key a profile carries is kept.

## The open chat

- A chat loads in pages (`Page` in `messages.rs`): where it opens, its
  newest messages, those around one, and those next to the loaded ones.
  A page's event is queued while the store is held, so what changes
  after it always comes after it.
- `history_list.cpp` holds messages without gaps between them: one that
  comes after an end that isn't loaded waits for its page. However they
  are laid out again, `updateSize` keeps what was in view where it was,
  or the chat at its newest message.
- It opens at the first unread message, under "Unread messages"; a
  message request at its start, any other at its newest message
  (Desktop's `loadNewestMessages`). The bar also goes over the first
  message that comes while nobody looks, until we write.
- What was in view to its end, with what's before it, is read, if the
  window is active (`History::Widget::checkSeen`, Desktop's
  `Timeline.dom.tsx`). Opening a chat only takes back its being marked
  unread.

## Search

`search.rs` finds messages like Desktop's `searchMessages`, in a full-text
index (`messages_search`, FTS5): each word of the query has to begin one of
the message's, or of the name of someone it mentions. What's a word is
decided in Rust, like in Signal's tokenizer. Triggers on `messages` note
what's new in `messages_to_index`, and it's indexed many at once, in the
background and before a search, as one by one takes longer than storing the
messages. What's edited or deleted leaves the index right away and for good,
as disappearing messages have to (`secure-delete`).

## What the phone keeps

`storage.rs` reads contacts, groups, call links and the account's settings
from the storage service (Signal-Desktop's `storage.preload.ts` and
`storageRecordOps.preload.ts`), once we have caught up and when the phone
says there's something new (`Shared::sync_storage`):

- A record that changes gets a new id, so of a new manifest only the ones
  whose ids we haven't read are fetched (`Progress`). `RECORDS_VERSION`
  grows with what we take from records, which has all of them read again.
- If the manifest or a record doesn't decrypt, nothing is taken over and
  the phone is asked for the account's keys, once a day
  (`request_keys`); they come as a `Keys` sync (`take_new_keys`). Other
  failures are tried again after a pause.
- We never write there, so what's muted, archived, pinned or named here
  isn't in it, and a block only once the phone heard of it. The
  `apply_phone_*` functions in `messages.rs` therefore take over only
  what the phone changed since it last said, which `phone_*` columns
  keep. The phone's block list (`Receiver::handle_blocked_sync`) goes the
  same way.
- `Shared::update_account` is how our account changes, like when its
  record has a new profile key (`follow_profile_key`); workers ask for
  `self.account()` each time instead of keeping a copy.
- After linking and with each new version the phone is asked for its
  contact list, settings and block list (`Shared::request_syncs`).
- The account's settings are items in `account.rs`. What the UI needs of
  them is in the `phone_settings` event: whether we may make link
  previews, and the timer that chats get with our first message
  (`Store::apply_default_timer`). Which calls, mentions and replies come
  through a muted chat is in the chat itself (`notify_sql` in
  `messages.rs`, set for the chat or for all).

## Our keys and number

- The keys others start sessions with are kept stocked and fresh on the
  server (`keys.rs`, Signal-Desktop's `maybeUpdateKeys`), checked every
  two days and with each new version. Those whose upload got no answer
  stay, as the server may have them, but aren't taken for replaced
  (`confirmed`); only what it turned down goes.
- When the phone changes our number, a `PniChangeNumber` sync brings the
  keys of the identity that goes with it. The receiver takes those at once
  (`handle_number_change`, Desktop's `#handlePNIChangeNumber`), as the next
  envelope may need them; `Shared::take_new_number` then changes our
  account, forgets what was issued for the old number and has the phone's
  keys replaced with our own. Envelopes for any other number are dropped.
- Something sent to our number that doesn't decrypt may mean we missed
  such a change, so its identity is compared with the server's
  (`keys::check_number`, Desktop's `checkOurPniIdentityKey`). If it's
  another, or the server refuses our number's keys, this device has to be
  linked again.

## Groups

Group state comes from the storage service host via `groups::fetch`,
which needs zkgroup auth credentials. Our changes go through
`Shared::change_group` (Signal-Desktop's `modifyGroupV2`): fetch, build
`GroupChange.Actions` from the `groups::*_change` builders, PATCH it
(again on 409), show the signed change as a notice, fetch again, then send
it to the members as a group update with the change in its
`GroupContextV2`. Who is invited or asks to join is in `group_pending`,
our role per group in `Conversation.group`.

A message with content is dropped when we or its sender aren't in its
group, or only admins send and the sender isn't one
(`Receiver::group_refuses`, Desktop's `handleDataMessage`); reactions and
votes need only a member. What we know of the group is what we fetched
and then every change that messages told us of (`group_senders.rs`,
Desktop's `updateGroupViaSingleChange`), each shown as a notice once.
When someone who can't write by that knows a newer revision, their
message waits in `unprocessed` while the group is fetched, and those
after it wait too (`process` in `connection.rs`); if that fails, it
counts. Replies to stories are dropped in groups, where Desktop shows
them with the story we don't have.

What we get when catching up was sent to the group as it was then, which
a newer state must not be held against: someone may have written and then
left. So a group we know is fetched again only once we have all there was
(Desktop's `waitForEmptyEventQueue`). One fetched earlier, being new or
because we write to it, is marked `ahead`: its messages are taken until
they reach its revision, or there are no more. Changes we heard of
meanwhile are taken again on top of a state that's older than they are.

Not every change comes with a message, so opening a group's chat fetches
the group again too, at most every five minutes (`Shared::groups_due`).

A group an admin ended (`groups.ended`, the server's `terminated`) keeps
its chat and members, but we no longer count as one (`is_member`), so
nothing is sent there, taken from there or changed. That someone else
ended it counts as unread, unlike other changes.

## Kinds of messages

- Pins and group admins' deletes are in `pins.rs` (Signal-Desktop's
  `PinnedMessages.preload.ts` and `canDeleteForEveryone.preload.ts`):
  `pinned_messages` rows that the expiry loop drops when they run out,
  a `GroupUpdate::Pinned` notice whose `Message.notice_target` the UI
  jumps to, and `messages.deleted_by` for the admin who deleted a
  message. The UI asks for a chat's pins with `load_pinned_messages`
  and gets `pinned_messages` again whenever they change.
- Polls (`polls.rs`) are messages whose body is the question, with a
  `polls` row and one `poll_votes` row per voter holding their latest
  vote (Signal-Desktop's voteCount decides which is latest). Votes and
  endings change the poll message; ending also leaves a notice
  (`GroupUpdate::PollEnded`, also in 1:1 chats).
- Attachments at a negative position aren't files of the message: -1
  is a link preview's picture, -2 a long text (`text/x-signal-plain`,
  `long_text.rs`), whose download becomes the body, -3 a shared
  contact's photo.
- Another device can delete one file of a message, which it names by the
  sender's id for it, the digest or the file's hash
  (`Store::delete_attachment`); those after it move up a position.
- Shared contacts (`shared_contacts.rs`) are messages whose body is the
  name, with the card as JSON in `shared_contacts`; "Message" follows
  Signal-Desktop's `resolveSharedContact`, and the chat with a contact's
  ACI is made only when it's clicked.
- View-once messages (`view_once.rs`) are `messages.view_once` with their
  one attachment until opened, then `viewed` without it; the UI reads the
  file before telling the core, which erases it.
- What Shingo can't show yet (payments, donations...) is stored as a
  message whose body says what came, flagged `unsupported`
  (`unsupported.rs`), so nothing arrives without a trace.

## Files and media

- Avatars and attachments are files under the data directory
  (`avatars/`, `attachments/`), referenced from the database by relative
  path and encrypted under a key derived from the database key
  (`local_files.rs`). A plain database from before SQLCipher is
  encrypted in place at startup.
- Attachments download like Signal-Desktop's AttachmentDownloadManager:
  six at a time, the one queued last first (`Store::claim_next_download`),
  so a new message's photo or one the user clicked never waits behind a
  transferred history's backlog; into `downloads/<id>` so a later try
  resumes; 404 (403 on CDN 0) is final, other failures try again after
  30 s, 5 min, 50 min and 6 h, then fail, and show as clickable while
  they wait. Ones older than `attachments::TRANSIT_MAX_AGE` can't be on
  Signal's servers and aren't queued (taken out at startup and after a
  transfer).
- Uploads (`uploads.rs`) that break off ask the CDN how much it has and
  go on from there, on CDN 2 (Google's resumable uploads) like Desktop's
  putEncryptedAttachment and on CDN 3 (TUS) like its
  `tusProtocol.node.ts`; three tries in a row that got nothing through
  give up. They have no limit in total (`https::upload`), only a minute
  without any data moving breaks them off. Only a 2xx means the CDN has
  the whole file: Desktop also takes CDN 2's 308 for that, which says
  some of it is missing.
- Signal-Desktop only ever saves files; here a click opens them in the
  system's app (`Media::OpenAttachment`), which may be one that runs
  them, like Wine. So what Desktop's isFileDangerous refuses by its name
  is neither sent, opened nor saved, and what the system would run by
  its type or content is only saved. Names lose the characters that turn
  the reading direction as they're stored (`attachments::readable_name`).
- Voice messages, audio and video play through Qt Multimedia's FFmpeg
  backend from the decrypted file in memory: one app-wide
  `Media::AudioPlayer` (`media/media_player.h`, on `Data::Session`) and
  the viewer for video. What the sender's app didn't send (an audio
  file's waveform and length, a video's length, size and first frame)
  `Media::Prober` (`media/media_probe.h`) measures once and the core
  keeps (`attachments.waveform`, `duration`, `thumbnail`). The seeded
  chat with Bob has voice messages, an audio file and a short YUV4MPEG2
  video, which FFmpeg plays without a codec. A played voice message is
  `messages.viewed`, sent on as Signal's viewed receipt and sync.

## Calls

- Group calls: the calls library talks to Signal's call server itself
  (ureq on rustls, `calls/src/http.rs`); the core gives it the members
  and the token from /v2/groups/token. Group call messages
  (CallMessage.opaque) go like other group messages, with our sender
  key (`Outgoing::send_call_message_to_group`).
- Call links: the calls library makes and parses their keys
  (`shingo_calls_query`, answered at once) and talks to the call server;
  the core makes the zkgroup presentations, keeps them in `call_links`
  and syncs new ones with CallLinkUpdate. Their calls are group calls
  whose conversation id is `link:<room id in hex>`.
