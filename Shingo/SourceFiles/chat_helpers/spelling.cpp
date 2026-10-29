// This file is part of Shingo, a native Signal client.
#include "chat_helpers/spelling.h"

#include "core/integrations.h"
#include "core/settings.h"
#include "spellcheck/platform/platform_spellcheck.h"
#include "spellcheck/spellcheck_utils.h"
#include "spellcheck/spellcheck_value.h"
#include "spellcheck/spelling_highlighter.h"
#include "ui/format.h"
#include "ui/qt_object_factory.h"
#include "ui/widgets/fields/input_field.h"

#include <QtCore/QCryptographicHash>
#include <QtCore/QDir>
#include <QtCore/QFile>
#include <QtGui/QGuiApplication>
#include <QtGui/QInputMethod>
#include <QtNetwork/QNetworkAccessManager>
#include <QtNetwork/QNetworkReply>

namespace Spelling {
namespace {

// LibreOffice's dictionaries as of a known commit, so that what we
// download can be checked against the hashes below.
constexpr auto kRepository = "https://raw.githubusercontent.com/"
	"LibreOffice/dictionaries/4f1df64b2e8e14751aa7c2205d170ca016071315/";

// Like Telegram's spellchecker_common.cpp: English and Portuguese have
// dictionaries for several countries, the rest one per language.
constexpr auto kLangsForCountries = { QLocale::English, QLocale::Portuguese };
constexpr auto kDefaultCountries = { QLocale::UnitedStates, QLocale::Brazil };

[[nodiscard]] int Id(
		QLocale::Language language,
		QLocale::Country country = QLocale::AnyCountry) {
	if (country == QLocale::AnyCountry
		|| ranges::contains(kDefaultCountries, country)) {
		return int(language);
	}
	return int(language) * 1000 + int(country);
}

[[nodiscard]] int LanguageFromLocale(const QLocale &locale) {
	return ranges::contains(kLangsForCountries, locale.language())
		? Id(locale.language(), locale.country())
		: Id(locale.language());
}

[[nodiscard]] QString DictionariesPath() {
	return Core::WorkingDir() + u"dictionaries"_q;
}

// Where the files of a dictionary go and what they are called, which is
// what Telegram's Hunspell controller looks for.
[[nodiscard]] QString FileStem(int id) {
	const auto name = Spellchecker::LocaleFromLangId(id).name();
	return u"%1/%2/%2"_q.arg(DictionariesPath(), name);
}

// What git calls the file's hash.
[[nodiscard]] QByteArray BlobHash(const QByteArray &data) {
	auto hash = QCryptographicHash(QCryptographicHash::Sha1);
	hash.addData("blob " + QByteArray::number(data.size()) + '\0');
	hash.addData(data);
	return hash.result().toHex();
}

[[nodiscard]] QNetworkAccessManager *Network() {
	static const auto result = new QNetworkAccessManager(qApp);
	return result;
}

[[nodiscard]] rpl::variable<bool> &Enabled() {
	static auto result = rpl::variable<bool>(Core::SpellcheckerSetting());
	return result;
}

void ApplyLanguages() {
	Platform::Spellchecker::UpdateLanguages(Enabled().current()
		? EnabledDictionaries()
		: std::vector<int>());
}

std::unique_ptr<Loader> Background;
rpl::event_stream<int> BackgroundChanges;

void DownloadInBackground(std::vector<int> ids) {
	if (ids.empty()) {
		return;
	}
	const auto id = ids.front();
	ids.erase(begin(ids));
	const auto next = [=] {
		auto enabled = Core::DictionariesSetting();
		if (DictionaryExists(id) && !ranges::contains(enabled, id)) {
			enabled.push_back(id);
			SetEnabledDictionaries(std::move(enabled));
		}
		DownloadInBackground(ids);
	};
	if (DictionaryExists(id)) {
		next();
		return;
	}
	Background = std::make_unique<Loader>(id, [=] {
		// Done from inside the loader.
		crl::on_main([=] {
			Background = nullptr;
			BackgroundChanges.fire(0);
			next();
		});
	});
	BackgroundChanges.fire_copy(id);
}

// Like Telegram's DefaultLanguages: the keyboard's, the system's and the
// interface's.
[[nodiscard]] std::vector<int> DefaultLanguages() {
	auto result = std::vector<int>();
	const auto append = [&](const QLocale &locale) {
		const auto id = LanguageFromLocale(locale);
		if (!ranges::contains(result, id)
			&& ranges::contains(Dictionaries(), id, &Dictionary::id)) {
			result.push_back(id);
		}
	};
	if (const auto method = QGuiApplication::inputMethod()) {
		append(method->locale());
	}
	append(QLocale::system());
	append(QLocale(QLocale::English));
	return result;
}

void DownloadDefault() {
	if (!Enabled().current() || !Core::AutoDownloadDictionariesSetting()) {
		return;
	}
	const auto enabled = Core::DictionariesSetting();
	if (!enabled.empty() && ranges::all_of(enabled, DictionaryExists)) {
		return;
	}
	DownloadInBackground(DefaultLanguages());
}

} // namespace

const std::vector<Dictionary> &Dictionaries() {
	static const auto result = std::vector<Dictionary>{
		{ Id(QLocale::English), u"en/en_US"_q, 554967, "290acfe87caf0f7ef44cf04dba4cd3b3cf2dbc58", "b41fd203e6daf76934db99dec6572a230516368a" },
		{ Id(QLocale::English, QLocale::UnitedKingdom), u"en/en_GB"_q, 1274729, "9a084c73a41341c96ca25cb35d35aba8542d56f2", "3237865eb11f85c34a650f18757c9c54f3d98bd3" },
		{ Id(QLocale::English, QLocale::Australia), u"en/en_AU"_q, 557541, "290acfe87caf0f7ef44cf04dba4cd3b3cf2dbc58", "c7e8ccb71535d1c854ee0ba71cf27cfc93ac48ba" },
		{ Id(QLocale::English, QLocale::Canada), u"en/en_CA"_q, 554788, "290acfe87caf0f7ef44cf04dba4cd3b3cf2dbc58", "8399e7ca1906e0f89f0fe4da5a05b67f4ccf787f" },
		{ Id(QLocale::Afrikaans), u"af_ZA/af_ZA"_q, 1219855, "33348f4ed8e11a04f146edc79debd6c983d4cc2d", "582bf75110080f296d1d597f27eb9c98d1ea5c2e" },
		{ Id(QLocale::Arabic), u"ar/ar"_q, 7304110, "42285cff6415879518b46bd05ce9d89e4a30d153", "3fc60d11d07d869c979e1b7c22d96453cb13fb67" },
		{ Id(QLocale::Belarusian), u"be_BY/be-official"_q, 10791156, "4c1aa6651e3e51cbc9835e69e62dd22e333afaaf", "dd9de938f5d059e8478cc7ddf1dab65de2ab0e65" },
		{ Id(QLocale::Bulgarian), u"bg_BG/bg_BG"_q, 1624520, "84e1bbb99c8a16980074db28c487621a9aa59272", "0b19dc57f5b9934f3ba7c8b86caa0769dcbc436b" },
		{ Id(QLocale::Bangla), u"bn_BD/bn_BD"_q, 2363106, "969885f6f73bd6fe655979110238d4d20753c844", "dbd9ff9e6899b9440a3d2b3d2aa933422321fbfd" },
		{ Id(QLocale::Bosnian), u"bs_BA/bs_BA"_q, 357331, "196ab5e9d9f84eeb19904ef8794a87d0eeb88e33", "47e994509e95a049e98992fc663e5a66f6e88f85" },
		{ Id(QLocale::Catalan), u"ca/dictionaries/ca"_q, 3138601, "bec76152f8d7e528a889b3689e6a63f3d30624bc", "f781edfad28fa81201bc7f414ebece62846b0e61" },
		{ Id(QLocale::Czech), u"cs_CZ/cs_CZ"_q, 3767937, "9ebd2c44607cb515a1f69d96c3215cd27ccb523c", "eef8d834994a592926e0e2aed005f38beaed7deb" },
		{ Id(QLocale::Danish), u"da_DK/da_DK"_q, 3977108, "97b224bff19f29c702a3df1237444ca9a877547e", "f5e6ca77405c2d0725c4ba0ecc3ae26f4204cb20" },
		{ Id(QLocale::German), u"de/de_DE_frami"_q, 4375970, "12b9b584bd0806589bb499ae2967ae42b5cf87a6", "3d02c29db21679f65331a1ba5bb068babbb5fb45" },
		{ Id(QLocale::Greek), u"el_GR/el_GR"_q, 10141037, "5d1c46c359b26ca4ce79ecb0ad5a33055664e40b", "6e95b425672375218813f3d446372ae54e65710c" },
		{ Id(QLocale::Spanish), u"es/es_ES"_q, 885191, "8ece2647bffe4e36f5deaf38f1a40e7452e9edf6", "4a1b9b29175abc663949c16aacd5650475cc4f85" },
		{ Id(QLocale::Estonian), u"et_EE/et_EE"_q, 4620177, "303980f77944bbadc87b2ff3aa422764c98fafb0", "639e86962a4a892768b3f53bf3e9ceb2f180f418" },
		{ Id(QLocale::Persian), u"fa_IR/fa-IR"_q, 2581429, "35f26b106baec21af94e7e9a62867ab607f4999e", "a9de32bc9833896f47f8b6fc82691ee710252ea2" },
		{ Id(QLocale::French), u"fr_FR/dictionaries/fr"_q, 1436360, "bc5cee894fa19d37c10b65192128677fbbc68ccb", "fdb058b940dbb690ac17c0c8e231497d678d216e" },
		{ Id(QLocale::Galician), u"gl/gl_ES"_q, 9488803, "6af2e365c9a13fbebe12ae66495da8585767426a", "d707bfc8741e52a6932cc9f0e1fe6c161fbdf2ec" },
		{ Id(QLocale::Hebrew), u"he_IL/he_IL"_q, 7875142, "eaaa52e2eb54a0426d8f14491b4623757101733b", "1893d41682b72b53f328021f4a9563e5b06f1c09" },
		{ Id(QLocale::Hindi), u"hi_IN/hi_IN"_q, 5017506, "6fca3ed326ab982de207ae120efc1659fc90d093", "146545b06232a3fbd241f5709e999e29062bfa47" },
		{ Id(QLocale::Croatian), u"hr_HR/hr_HR"_q, 827621, "3e9131271e063e5e41a2f14a93fa91c0eab6ef64", "050409744d22ee4dc7f1f83afa2f49b076f80bad" },
		{ Id(QLocale::Hungarian), u"hu_HU/hu_HU"_q, 4102411, "b808cb467449684a642b631a205ecbddc9dc8e1c", "a39532ed2967a62ee6218c8e363fb97642a3a472" },
		{ Id(QLocale::Indonesian), u"id/id_ID"_q, 468974, "6b1b68cdc83246434c2c87358dbd56470c26b17a", "b7dbe8e70d11262536d56d710a9072b6e186084a" },
		{ Id(QLocale::Icelandic), u"is/is"_q, 2763872, "888cc1a5adfdd8f9460851c129d80d3a58771bba", "e17932e4e8dbd2dc401d20aba15f53ef2de697fa" },
		{ Id(QLocale::Italian), u"it_IT/it_IT"_q, 1365137, "33baffde761b2e2ca2fe9b3bcf54d928b29f3cd4", "bb7549a2819ffd722ea7ff3509c56e7316ae84f0" },
		{ Id(QLocale::Korean), u"ko_KR/ko_KR"_q, 13958942, "07da872819098044aca77f45f77028bf3781d3b8", "88ba338618c7ab5d3128bff77f6b8706ddc1d87a" },
		{ Id(QLocale::Lithuanian), u"lt_LT/lt"_q, 1280898, "29cdfc05350e4e9fa5a6f72358792db5c8735a0b", "31af587645d2ad1d1e1f3718bc88203cb2dd996e" },
		{ Id(QLocale::Latvian), u"lv_LV/lv_LV"_q, 1975306, "ad29c4cee3d2e3a5731bf23a249273d45e692d5c", "fcdad2047aea7fd27914490ff73ccba90878680b" },
		{ Id(QLocale::NorwegianBokmal), u"no/nb_NO"_q, 9353647, "33ec7dfa33e3ee3528a469ec07e817d1a504a3b6", "761ead5428d126099bbb8c4e3522a15a6249aa40" },
		{ Id(QLocale::NorwegianNynorsk), u"no/nn_NO"_q, 6481290, "561b8e48e5adc290a4232abd7f0251b42d65fdf4", "166c3a7b254a0f42a230549e358ddfce5ed582a8" },
		{ Id(QLocale::Dutch), u"nl_NL/nl_NL"_q, 2534803, "28c160b72e6e6779d910d91e105a3df9b26f79c3", "444fd9c6243b0e4c873786f32e086fd9ed0a6075" },
		{ Id(QLocale::Polish), u"pl_PL/pl_PL"_q, 5509638, "a57905a9ca3473313613322c05ed63ea75f11839", "0a6df9f690a40c87269eb2b1863f06741129d15a" },
		{ Id(QLocale::Portuguese), u"pt_BR/pt_BR"_q, 5457487, "4664ad6fc893e5683c1140eab8c1e1faeca802d3", "849c1dcaf873e72e364f7a64b6f1f2a679bbb097" },
		{ Id(QLocale::Portuguese, QLocale::Portugal), u"pt_PT/pt_PT"_q, 1581066, "ef6aaf55ccc2cfba2948cf5a92eb5f4849634c12", "2b6da831cdf48eeb3df605ad2841732ef5f13981" },
		{ Id(QLocale::Romanian), u"ro/ro_RO"_q, 2257589, "757892ee0d74c778cedebfdd2a07ef135ddd3e7b", "1a843e14aaa3458b6550a06567d648749903293c" },
		{ Id(QLocale::Russian), u"ru_RU/ru_RU"_q, 3544427, "b6bef6d261914c579542b59c89dd03b83ae5927c", "e5cfd3614c2303be12da481198b5d914e592da9c" },
		{ Id(QLocale::Slovak), u"sk_SK/sk_SK"_q, 3587483, "a1a9eaab1e519059c4c4667486805bbbf2d6144b", "7ce548b22afc2644a1e5f16b830e71ac147070b6" },
		{ Id(QLocale::Slovenian), u"sl_SI/sl_SI"_q, 2982496, "9f2397ee45c3343d2da8a973490cf2bbb6848a1a", "6a3ce6bd62cd017a731c47492fb5cd81fb136e38" },
		{ Id(QLocale::Albanian), u"sq_AL/sq_AL"_q, 2734549, "62978266524af9304e2c296b3ef76521b0338fd4", "f52338bef93ac732f8a77f8e9201372526caf8ef" },
		{ Id(QLocale::Serbian), u"sr/sr"_q, 6779805, "4d34e90c5cc2f540de81868024178f1c00148b50", "428c7492fc867827733e9c5df29eab419efed167" },
		{ Id(QLocale::Swedish), u"sv_SE/dictionaries/sv_SE"_q, 3957514, "e92dc32f272a6dda7adec0e06e1457e11e7ee9a3", "5dc894a20218a96c12ba64e6a3ee3c007efac1d3" },
		{ Id(QLocale::Tamil), u"ta_IN/ta_IN"_q, 2434421, "985b2107110dd6bff12e6321956053afdbb168ff", "95af60d3f9accc163587d96c5640b5853f470854" },
		{ Id(QLocale::Telugu), u"te_IN/te_IN"_q, 3402432, "148aca62107fa52eb2f8f2671e5ba2a6bd0724d8", "cfed8626ecbd39e0ccd694c685d9fa4c34c33f2b" },
		{ Id(QLocale::Thai), u"th_TH/th_TH"_q, 1241509, "c830be2f7aecbd566dbddc1dda55f771371d4fd0", "477890cb3b17a1eb5e5aaf4bc6cf6d6b77dde167" },
		{ Id(QLocale::Turkish), u"tr_TR/tr_TR"_q, 38420593, "975fb9eb39d1759d2a6fe5bc358b6a9ad22d41e9", "341ed7c918b9b2a53db363a880ba897209e4d0fc" },
		{ Id(QLocale::Ukrainian), u"uk_UA/uk_UA"_q, 9131083, "2a604054953b9997b1b7250427fb244736a1c66b", "ff848bbb610332bec2fa867f91d7489154c3585d" },
		{ Id(QLocale::Vietnamese), u"vi/vi_VN"_q, 40640, "fd69df8a9e1b37865c3e31bc7b1786640ed2ee51", "d9395e9b75c613a830cb5a360e5932ab03d97c4c" },
	};
	return result;
}

QString DictionaryName(int id) {
	const auto native = [](int id) {
		const auto locale = Spellchecker::LocaleFromLangId(id);
		auto result = locale.nativeLanguageName();
		if (result.isEmpty()) {
			return QLocale::languageToString(locale.language());
		}
		result[0] = result[0].toUpper();
		return result;
	};
	const auto name = native(id);
	// The country only where the name doesn't tell them apart.
	const auto same = ranges::any_of(Dictionaries(), [&](
			const Dictionary &other) {
		return (other.id != id) && (native(other.id) == name);
	});
	return same
		? u"%1 (%2)"_q.arg(
			name,
			Spellchecker::LocaleFromLangId(id).nativeTerritoryName())
		: name;
}

bool DictionaryExists(int id) {
	const auto stem = FileStem(id);
	return QFile::exists(stem + u".aff"_q) && QFile::exists(stem + u".dic"_q);
}

void RemoveDictionary(int id) {
	QDir(QFileInfo(FileStem(id)).path()).removeRecursively();
	auto enabled = Core::DictionariesSetting();
	enabled.erase(ranges::remove(enabled, id), end(enabled));
	SetEnabledDictionaries(std::move(enabled));
}

QString StateDescription(const State &state) {
	return v::match(state, [](const Available &data) {
		return u"Download %1"_q.arg(Ui::FormatSize(data.size));
	}, [](const Loading &data) {
		const auto percent = (data.size > 0)
			? std::clamp(data.already * 100. / data.size, 0., 100.)
			: 0.;
		return u"%1%, %2 / %3"_q.arg(
			QString::number(int(base::SafeRound(percent))),
			Ui::FormatSize(data.already),
			Ui::FormatSize(data.size));
	}, [](const Ready &) {
		return u"Downloaded"_q;
	}, [](const Active &) {
		return u"Dictionary is enabled"_q;
	}, [](const Failed &) {
		return u"Failed"_q;
	});
}

Loader::Loader(int id, Fn<void()> done)
: _dictionary(*ranges::find(Dictionaries(), id, &Dictionary::id))
, _done(std::move(done))
, _state(Loading{ .size = _dictionary.size }) {
	request(false);
}

Loader::~Loader() {
	if (const auto reply = _reply.data()) {
		reply->abort();
		reply->deleteLater();
	}
}

int Loader::id() const {
	return _dictionary.id;
}

rpl::producer<State> Loader::state() const {
	return _state.value();
}

void Loader::request(bool dic) {
	const auto url = QUrl(QString::fromLatin1(kRepository)
		+ _dictionary.source
		+ (dic ? u".dic"_q : u".aff"_q));
	_reply = Network()->get(QNetworkRequest(url));
	const auto reply = _reply.data();
	const auto before = dic ? int64(_aff.size()) : int64(0);
	QObject::connect(reply, &QNetworkReply::downloadProgress, reply, [=](
			qint64 received,
			qint64 total) {
		_state = Loading{
			.already = before + received,
			.size = _dictionary.size,
		};
	});
	QObject::connect(reply, &QNetworkReply::finished, reply, [=] {
		received(dic);
	});
}

void Loader::received(bool dic) {
	const auto reply = base::take(_reply);
	if (!reply) {
		return;
	}
	reply->deleteLater();
	const auto data = (reply->error() == QNetworkReply::NoError)
		? reply->readAll()
		: QByteArray();
	const auto expected = dic ? _dictionary.dicHash : _dictionary.affHash;
	if (data.isEmpty() || BlobHash(data) != expected) {
		finish(false);
		return;
	} else if (!dic) {
		_aff = data;
		request(true);
		return;
	}
	const auto stem = FileStem(_dictionary.id);
	QDir().mkpath(QFileInfo(stem).path());
	const auto write = [](const QString &path, const QByteArray &data) {
		auto file = QFile(path);
		return file.open(QIODevice::WriteOnly)
			&& (file.write(data) == data.size());
	};
	const auto written = write(stem + u".aff"_q, _aff)
		&& write(stem + u".dic"_q, data);
	if (!written) {
		QFile::remove(stem + u".aff"_q);
		QFile::remove(stem + u".dic"_q);
	}
	finish(written);
}

void Loader::finish(bool success) {
	_aff = QByteArray();
	_state = success ? State(Ready()) : State(Failed());
	if (_done) {
		_done();
	}
}

Loader *BackgroundLoader() {
	return Background.get();
}

rpl::producer<int> BackgroundLoaderChanges() {
	return BackgroundChanges.events();
}

std::vector<int> EnabledDictionaries() {
	auto result = Core::DictionariesSetting();
	result.erase(
		ranges::remove_if(result, [](int id) { return !DictionaryExists(id); }),
		end(result));
	return result;
}

void SetEnabledDictionaries(std::vector<int> ids) {
	Core::SetDictionariesSetting(ids);
	ApplyLanguages();
}

rpl::producer<bool> SpellcheckerEnabledValue() {
	return Enabled().value();
}

void SetSpellcheckerEnabled(bool enabled) {
	Core::SetSpellcheckerSetting(enabled);
	Enabled() = enabled;
	ApplyLanguages();
	DownloadDefault();
}

void SetAutoDownload(bool enabled) {
	Core::SetAutoDownloadDictionariesSetting(enabled);
	DownloadDefault();
}

void Start() {
	static auto started = false;
	if (std::exchange(started, true)) {
		return;
	}
	Spellchecker::SetPhrases({ {
		{ &ph::lng_spellchecker_submenu, rpl::single(u"Spelling"_q) },
		{ &ph::lng_spellchecker_add, rpl::single(u"Add to Dictionary"_q) },
		{
			&ph::lng_spellchecker_remove,
			rpl::single(u"Remove from Dictionary"_q),
		},
		{ &ph::lng_spellchecker_ignore, rpl::single(u"Ignore word"_q) },
	} });
	QDir().mkpath(DictionariesPath());
	Spellchecker::SetWorkingDirPath(DictionariesPath());
	ApplyLanguages();
	DownloadDefault();

	// Switching the keyboard to another language brings its dictionary.
	if (const auto method = QGuiApplication::inputMethod()) {
		QObject::connect(method, &QInputMethod::localeChanged, [=] {
			if (Background
				|| !Enabled().current()
				|| !Core::AutoDownloadDictionariesSetting()) {
				return;
			}
			const auto id = LanguageFromLocale(method->locale());
			if (ranges::contains(Dictionaries(), id, &Dictionary::id)
				&& !DictionaryExists(id)) {
				DownloadInBackground({ id });
			}
		});
	}
}

void InitField(
		not_null<Ui::InputField*> field,
		Fn<void()> manageDictionaries) {
	using Spellchecker::SpellingHighlighter;
	Ui::CreateChild<SpellingHighlighter>(
		field.get(),
		SpellcheckerEnabledValue(),
		SpellingHighlighter::CustomContextMenuItem{
			u"Manage dictionaries"_q,
			std::move(manageDictionaries),
		});
}

} // namespace Spelling
