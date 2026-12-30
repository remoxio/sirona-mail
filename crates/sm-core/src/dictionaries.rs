// Hunspell dictionaries to download for the app's languages, from LibreOffice's collection at a fixed commit.
// Finnish has none (LibreOffice uses Voikko); Chinese and Japanese aren't checked word by word.
pub const SOURCE: &str =
    "https://raw.githubusercontent.com/LibreOffice/dictionaries/79195b017e6d70151337856c59e7d13d311d6630";

pub struct Dictionary {
    pub language: &'static str,
    // In the collection, without .aff/.dic.
    pub path: &'static str,
    // Saved as, so the speller finds it by language ("de" any de_*).
    pub name: &'static str,
    // SHA-256 of each file.
    pub aff: &'static str,
    pub dic: &'static str,
}

pub const ALL: &[Dictionary] = &[
    Dictionary {
        language: "en",
        path: "en/en_US",
        name: "en_US",
        aff: "e746c882dd6f303c2c46e7452804b9201115a6942cfeb15f18f8edf774d2e24e",
        dic: "f0b1a234bd178bdd01875b2a392a9647f888b8fe879f79c52aae62c2759b3647",
    },
    Dictionary {
        language: "bg",
        path: "bg_BG/bg_BG",
        name: "bg_BG",
        aff: "cb6bfc56d6b1e70c812061086d7ec5ad6aaf6d35acd927a035f1cee0188ea477",
        dic: "416f956a6e8f607565113eafc8bd35a4a5720df28c100b20e023845868b963cb",
    },
    Dictionary {
        language: "ca",
        path: "ca/dictionaries/ca",
        name: "ca_ES",
        aff: "abcca353b16af2d91be51d68899f47e5076a47489d08f696717fbac44074ddb8",
        dic: "4838bb46776f5d82a3823aa7abb17cd00b9dc0c301d1b6d002e1ab6558fa07ca",
    },
    Dictionary {
        language: "cs",
        path: "cs_CZ/cs_CZ",
        name: "cs_CZ",
        aff: "7ecb20620ecd46ebd9c36f3f33e69dd4eda385cba5b2bb4e6bc396d910e297f7",
        dic: "d8e8c88c006fdae72dac8c85df11b0c99a773e05a4ab0fcbe92244876668ca74",
    },
    Dictionary {
        language: "da",
        path: "da_DK/da_DK",
        name: "da_DK",
        aff: "ee4fe193d19b72aa64bc0d2b9bcdf44ee44f11d9b4e7dcf6da36fd0e91528561",
        dic: "298aabeca362ee2c71836c5c7748d22080a460bd7193e6fbd2471f27a70d0fd3",
    },
    Dictionary {
        language: "de",
        path: "de/de_DE_frami",
        name: "de_DE",
        aff: "646bf3333ac69c23e9d794533ee5241d6f755c359e8fe10a648f87613743d594",
        dic: "4ca3c958b0e5545910999bc246f668840bf8ede3df8e5e6790d05edd5a586c38",
    },
    Dictionary {
        language: "el",
        path: "el_GR/el_GR",
        name: "el_GR",
        aff: "868dfe13ad7d34251915a745e44d38542831463d56e60732ba3a5bc1dcca582a",
        dic: "e5b9b9c2cf05bbc59e03fe302b462dae85968f822f4fc219a8ed2879d6943720",
    },
    Dictionary {
        language: "es",
        path: "es/es_ES",
        name: "es_ES",
        aff: "e73a9bf8e1383f4986a5dc9e2fbed49371c0c61f511c626d15586bd433c1cad9",
        dic: "6975dddec3d5d2c676069537bc67b4b5f786c65c5d4cf6703a82acf779ac9ec1",
    },
    Dictionary {
        language: "et",
        path: "et_EE/et_EE",
        name: "et_EE",
        aff: "2fa53b7853762ec8c63ffa14b2d96d23433e3f2c2d3d218ad7c2461673099f95",
        dic: "cd1378434aefeaa8a31f49369dbf71caf4e6340badb5c2cf7a55820933ed4f13",
    },
    Dictionary {
        language: "fr",
        path: "fr_FR/dictionaries/fr",
        name: "fr_FR",
        aff: "c176610cd5dc4846806a65ddd029f422d87978bf58f224aa44222662a16a2de5",
        dic: "b78a868e31dd6e373b6c3217969afb898a9acde828a5e7ef97308da42218c88c",
    },
    Dictionary {
        language: "hi",
        path: "hi_IN/hi_IN",
        name: "hi_IN",
        aff: "3ab96772dc3d1cdbec4141798efb8b7a091b92c9acbeb5dfd3c4998a5c508302",
        dic: "1e01f962a02638ef73e3f8de3c44bfd854f7059d31c9fa96cff0b73a2840f9d9",
    },
    Dictionary {
        language: "hr",
        path: "hr_HR/hr_HR",
        name: "hr_HR",
        aff: "b33461b41ec30851f901af70dc44a2be6d3ad90196ff2d5b01e60695d8182465",
        dic: "9c517653968a69389ee240b658b12c9db3ea00ce5415086ab76ade5a725e469d",
    },
    Dictionary {
        language: "hu",
        path: "hu_HU/hu_HU",
        name: "hu_HU",
        aff: "f3a2748dd535cfde2142ab17d0f7f8e4787b03fb25a60829c69ac8d493db4802",
        dic: "97293d670ad4a3b8e7eebef7e25c6e8e939b914c64b6b4672b2bf416b768f990",
    },
    Dictionary {
        language: "id",
        path: "id/id_ID",
        name: "id_ID",
        aff: "c625d5b237a489c452cf1f9c666600103e8093667dff89e7030a24217995dc79",
        dic: "775ff17a52801f3d2ee80120952fb44cc9bac6c3cf61740de775e439851a5803",
    },
    Dictionary {
        language: "it",
        path: "it_IT/it_IT",
        name: "it_IT",
        aff: "951afaa19272f13555b8823e8bcf9ccf78f8fe1a07835bdfb912ab3e4d537c2b",
        dic: "bae1e3501dcd2a923669592493b3fde6c02aae7c7aab83bf5e5b49077e73dd64",
    },
    Dictionary {
        language: "ko",
        path: "ko_KR/ko_KR",
        name: "ko_KR",
        aff: "43a984d8f1e2309490b69cfde31832d217a0b31164c67661e293efc096083688",
        dic: "14117a72811ed6a083ed374ceb728b0846a689da6f4dbfe0a84d3b3bce124e80",
    },
    Dictionary {
        language: "lt",
        path: "lt_LT/lt",
        name: "lt_LT",
        aff: "79c6f8304490d1c8b27ec93e509b2f635d9bb21d45a2d41c15162b18c8ff897c",
        dic: "a751750b040623cf408cf1a3b6f6336141b55ac9519e54068dbeaa52eb395ccd",
    },
    Dictionary {
        language: "lv",
        path: "lv_LV/lv_LV",
        name: "lv_LV",
        aff: "a11f646c6905d6c96f3218ada4a6cf84129c9e6169720ac1a17f1707940a2890",
        dic: "bf7d054e28bc5e44df19410f3ed9d5fd8d6a4d8c051676650388c4e8d65c3148",
    },
    Dictionary {
        language: "nb",
        path: "no/nb_NO",
        name: "nb_NO",
        aff: "b9e828538222b3580d8adb4660d5bae9bc1fbe42e7c21fd3e01970efed96b4f8",
        dic: "aadaf9ea6b437b4edada54a2084e1c8dc00029addc6dfb4e15637f8e798dacc1",
    },
    Dictionary {
        language: "nl",
        path: "nl_NL/nl_NL",
        name: "nl_NL",
        aff: "f0233d4f721f4661cf5f4d05ed2739549322bf3b6b66764b55a38257e1e16e6f",
        dic: "bc28af45307700a9927ad5719184da44dfd7eed4f707b8c1477f6d8a21b586a6",
    },
    Dictionary {
        language: "pl",
        path: "pl_PL/pl_PL",
        name: "pl_PL",
        aff: "82973651651aa930335c865b339b98db376ca3dbf3a661b70b9eeb71fdf41dca",
        dic: "c0848440599eb88e5aca500418d5f389e562ec2c157b63dbe39d354658ffba49",
    },
    Dictionary {
        language: "pt-BR",
        path: "pt_BR/pt_BR",
        name: "pt_BR",
        aff: "21d8ad2a769a60e17e2b5ea4ef11d4d593a58b9e2a82d642ef82d6a4c5523865",
        dic: "a38bfb26b68ece2834e79fe83e48d5792652970ace12db89d1b9674bf9933183",
    },
    Dictionary {
        language: "pt-PT",
        path: "pt_PT/pt_PT",
        name: "pt_PT",
        aff: "975a209fcc892cb382fa5f34a28c391a39668661ce373ae071287809c5fcae24",
        dic: "e29ba2d7aa8a2ad43e9cb46ac6473064b661545c87002aea90e18899d98d3cc9",
    },
    Dictionary {
        language: "ro",
        path: "ro/ro_RO",
        name: "ro_RO",
        aff: "0c83a02f0ac5202c068e60e1aef5ce99e13d7f6c92ae8e68ca8b9e06829edfd1",
        dic: "c26a9356f598a0ae89e7be650f6bdd9ba70acce66b41d7ab14c0c68639b6ed33",
    },
    Dictionary {
        language: "sk",
        path: "sk_SK/sk_SK",
        name: "sk_SK",
        aff: "af67bbe8ea9dea74968ec01acd266b3f74177ca087ee6eb7898c576e0aef7a3d",
        dic: "3e3dbd5c6af8431a3a47652c69692f3f86d0cd82deb4418e49a057a33ef56063",
    },
    Dictionary {
        language: "sl",
        path: "sl_SI/sl_SI",
        name: "sl_SI",
        aff: "3cb3e84824959928c8004e07b37b9d2bcb84176095f514e134f006dbb14a0beb",
        dic: "e157aabf1a20d21f639d04cf79f019ff1a3eb623c6780a726ffa4293787fa0ab",
    },
    Dictionary {
        language: "sr",
        path: "sr/sr",
        name: "sr_RS",
        aff: "068bd94a48136ceb577a5a794097024af6ab7fbd82a6f75cad0531cc3bb92e0a",
        dic: "48f4590eb63c2337a53c5a3b89b9071a80ee0d13d786c639a66744ce53803c20",
    },
    Dictionary {
        language: "sv",
        path: "sv_SE/dictionaries/sv_SE",
        name: "sv_SE",
        aff: "97fc1a3cd998f62ba48366ac13398b919a17e991cb69115fa60bb861093406b9",
        dic: "bd44b19cd8c061fb1d2504dc676adc3a68d41a866c99d10c8163fc396049fcad",
    },
    Dictionary {
        language: "th",
        path: "th_TH/th_TH",
        name: "th_TH",
        aff: "a99ba46a0899a9155cd0d4f7f823ef9f5686281220ae2eb355c8b576d166e243",
        dic: "42e9f145eb6744a3a24c498e143229a7ce7fb2cb67c8e8e94b42fde808dbf28f",
    },
    Dictionary {
        language: "tr",
        path: "tr_TR/tr_TR",
        name: "tr_TR",
        aff: "a04a227b2ee45574000b876a1afa982e3436d49ebb97a7a796ddc5ec0cc8191b",
        dic: "48e5352c5770956b24f355265aef7649b25bcb4d933c0b254ea8b419c241f4bd",
    },
    Dictionary {
        language: "uk",
        path: "uk_UA/uk_UA",
        name: "uk_UA",
        aff: "2219dd15e9802adebc45722c60943b1472640260491af38dd3e43b07e75585e6",
        dic: "2e5a9e67be63bdb089b3459addb5d71113319d13768e277bcae20f3cc1ad5a93",
    },
    Dictionary {
        language: "vi",
        path: "vi/vi_VN",
        name: "vi_VN",
        aff: "b58b31ba3cfbf1c5a3730f2cceb8652604180770020f291d2cf6c6fecc9721f4",
        dic: "21d59c8385d2ac8d708bc5dfe83b62753d7769a8b2c9c38d319ce5c57bfba0c7",
    },
];

// The app's language ("pt-BR", "de") to its dictionary.
pub fn for_language(tag: &str) -> Option<&'static Dictionary> {
    ALL.iter()
        .find(|each| each.language == tag)
        .or_else(|| ALL.iter().find(|each| tag.split('-').next() == Some(each.language)))
}

// The .aff and .dic as text: many are in an ISO-8859 set named by the .aff's SET line, which is changed to UTF-8.
// A stray byte (Hungarian's .aff has a Latin-1 comment) becomes U+FFFD rather than losing the dictionary.
pub fn as_text(aff: &[u8], dic: &[u8]) -> Option<(String, String)> {
    let set = aff.split(|byte| *byte == b'\n').find_map(|line| line.strip_prefix(b"SET "));
    // Hunspell writes "ISO8859-2" where the standard label is "ISO-8859-2".
    let label = set.map_or("UTF-8".into(), |set| String::from_utf8_lossy(set).trim().replace("ISO8859", "ISO-8859"));
    let encoding = encoding_rs::Encoding::for_label(label.as_bytes())?;
    let decode = |bytes: &[u8]| encoding.decode(bytes).0.into_owned();
    let aff = decode(aff);
    let aff: Vec<&str> = aff.lines().map(|line| if line.starts_with("SET ") { "SET UTF-8" } else { line }).collect();
    Some((aff.join("\n"), decode(dic)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_a_latin_2_dictionary_as_text() {
        let (aff, dic) = super::as_text(b"SET ISO8859-2\nTRY a\n", b"1\n\xb3\xf3d\xbc\n").unwrap();
        assert_eq!((aff.as_str(), dic.as_str()), ("SET UTF-8\nTRY a", "1\nłódź\n"));
        assert_eq!(super::as_text(b"SET UTF-8\n", b"a\xff").unwrap().1, "a\u{fffd}");
        assert!(super::as_text(b"SET NOSUCH\n", b"").is_none());
    }

    #[test]
    fn every_language_but_finnish_and_chinese_has_one() {
        let tags = crate::l10n::languages().into_iter().map(|language| language.tag);
        let missing: Vec<String> = tags.filter(|tag| super::for_language(tag).is_none()).collect();
        assert_eq!(missing, ["fi", "ja", "zh-Hans", "zh-Hant"]);
        assert_eq!(super::for_language("pt-PT").unwrap().name, "pt_PT");
    }
}
