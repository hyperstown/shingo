// This file is part of Shingo, a native Signal client.
#pragma once

#include "base/weak_ptr.h"

#include <QtCore/QPointer>

class QNetworkReply;

namespace Ui {
class InputField;
} // namespace Ui

// Spell checking like Telegram's, with Hunspell dictionaries downloaded
// from LibreOffice's repository instead of Telegram's servers.
namespace Spelling {

struct Dictionary {
	// Telegram's ids: a QLocale::Language, or for other countries of
	// English and Portuguese the language times 1000 plus the country.
	int id = 0;
	// Where the two files are in the repository, without the extensions.
	QString source;
	int64 size = 0;
	// The git hashes of the .aff and .dic files.
	const char *affHash = nullptr;
	const char *dicHash = nullptr;
};
[[nodiscard]] const std::vector<Dictionary> &Dictionaries();
[[nodiscard]] QString DictionaryName(int id);
[[nodiscard]] bool DictionaryExists(int id);
void RemoveDictionary(int id);

struct Available {
	int64 size = 0;

	friend inline bool operator==(
		const Available &,
		const Available &) = default;
};
struct Loading {
	int64 already = 0;
	int64 size = 0;

	friend inline bool operator==(const Loading &, const Loading &) = default;
};
struct Ready {
	friend inline bool operator==(const Ready &, const Ready &) = default;
};
struct Active {
	friend inline bool operator==(const Active &, const Active &) = default;
};
struct Failed {
	friend inline bool operator==(const Failed &, const Failed &) = default;
};
using State = std::variant<Available, Loading, Ready, Active, Failed>;
[[nodiscard]] QString StateDescription(const State &state);

// Downloads a dictionary's files and checks them against their hashes.
// `done` runs when it's over, either way.
class Loader final : public base::has_weak_ptr {
public:
	Loader(int id, Fn<void()> done);
	~Loader();

	[[nodiscard]] int id() const;
	[[nodiscard]] rpl::producer<State> state() const;

private:
	void request(bool dic);
	void received(bool dic);
	void finish(bool success);

	const Dictionary _dictionary;
	const Fn<void()> _done;
	QPointer<QNetworkReply> _reply;
	QByteArray _aff;
	rpl::variable<State> _state;

};

// What downloads the dictionaries of our languages by itself, one by one.
[[nodiscard]] Loader *BackgroundLoader();
// The language it started on, 0 when it stopped.
[[nodiscard]] rpl::producer<int> BackgroundLoaderChanges();

// The enabled dictionaries that are downloaded.
[[nodiscard]] std::vector<int> EnabledDictionaries();
void SetEnabledDictionaries(std::vector<int> ids);

[[nodiscard]] rpl::producer<bool> SpellcheckerEnabledValue();
void SetSpellcheckerEnabled(bool enabled);
void SetAutoDownload(bool enabled);

// Sets spell checking up and downloads what our languages need.
void Start();

// Underlines misspelled words in the field and adds the Spelling menu.
void InitField(
	not_null<Ui::InputField*> field,
	Fn<void()> manageDictionaries);

} // namespace Spelling
