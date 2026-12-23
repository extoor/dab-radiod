//! The registered codes of ETSI TS 101 756 V2.4.1 as radiod gives them out: countries as ISO
//! 3166-1, languages as ISO 639 (a page or an app names them in its own language), programme
//! types and user applications by their English names; and what the FIC's groups are.

/// The country of a service or an ensemble: the extended country code (FIG 0/9) and the
/// country id, the first digit of its id (tables 3 and 7: Europe and its neighbours,
/// Australia; elsewhere the caller has the `ecc` itself).
pub fn country(ecc: u8, id: u16) -> Option<&'static str> {
    // one row per ECC, by country id 1 … F; "" — not assigned, or to no ISO country
    let row: [&str; 15] = match ecc {
        0xe0 => [
            "DE", "DZ", "AD", "IL", "IT", "BE", "RU", "PS", "AL", "AT", "HU", "MT", "DE", "", "EG",
        ],
        0xe1 => [
            "GR", "CY", "SM", "CH", "JO", "FI", "LU", "BG", "DK", "GI", "IQ", "GB", "LY", "RO",
            "FR",
        ],
        0xe2 => [
            "MA", "CZ", "PL", "VA", "SK", "SY", "TN", "", "LI", "IS", "MC", "LT", "RS", "ES", "NO",
        ],
        0xe3 => [
            "ME", "IE", "TR", "", "TJ", "", "", "NL", "LV", "LB", "AZ", "HR", "KZ", "SE", "BY",
        ],
        0xe4 => [
            "MD", "EE", "MK", "", "", "UA", "XK", "PT", "SI", "AM", "UZ", "GE", "", "TM", "BA",
        ],
        0xe5 => ["", "", "KG", "", "", "", "", "", "", "", "", "", "", "", ""],
        0xf0 => [
            "AU", "AU", "AU", "AU", "AU", "AU", "AU", "AU", "SA", "AF", "MM", "CN", "KP", "BH",
            "MY",
        ],
        _ => return None,
    };
    let n = usize::from(id >> 12).checked_sub(1)?;
    Some(row[n]).filter(|c| !c.is_empty())
}

/// The language of a code (tables 9 and 10); none: unknown, not a language (clean feed), or
/// none of ISO 639's of today (Serbo-Croat, Moldavian).
pub fn language(code: u8) -> Option<&'static str> {
    const LATIN: [&str; 0x2b] = [
        "sq", "br", "ca", "hr", "cy", "cs", "da", "de", "en", "es", "eo", "et", "eu", "fo", "fr",
        "fy", "ga", "gd", "gl", "is", "it", "se", "la", "lv", "lb", "lt", "hu", "mt", "nl", "no",
        "oc", "pl", "pt", "ro", "rm", "sr", "sk", "sl", "fi", "sv", "tr", "nl", "wa",
    ];
    // 0x45 … 0x7f
    const OTHERS: [&str; 0x3b] = [
        "zu", "vi", "uz", "ur", "uk", "th", "te", "tt", "ta", "tg", "sw", "srn", "so", "si", "sn",
        "", "rue", "ru", "qu", "ps", "pa", "fa", "pap", "or", "ne", "nd", "mr", "", "ms", "mg",
        "mk", "lo", "ko", "km", "kk", "kn", "ja", "id", "hi", "he", "ha", "gn", "gu", "el", "ka",
        "ff", "prs", "cv", "zh", "my", "bg", "bn", "be", "bm", "az", "as", "hy", "ar", "am",
    ];
    let code = usize::from(code);
    let of = match code {
        0x01..=0x2b => LATIN[code - 1],
        0x45..=0x7f => OTHERS[code - 0x45],
        _ => return None,
    };
    Some(of).filter(|l| !l.is_empty())
}

/// A programme type (table 12, everywhere but North America); none: "no programme type" and
/// the codes not used.
pub fn programme(code: u8) -> Option<&'static str> {
    const NAMES: [&str; 29] = [
        "News",
        "Current Affairs",
        "Information",
        "Sport",
        "Education",
        "Drama",
        "Culture",
        "Science",
        "Varied",
        "Pop Music",
        "Rock Music",
        "Easy Listening Music",
        "Light Classical",
        "Serious Classical",
        "Other Music",
        "Weather",
        "Finance",
        "Children's Programmes",
        "Social Affairs",
        "Religion",
        "Phone In",
        "Travel",
        "Leisure",
        "Jazz Music",
        "Country Music",
        "National Music",
        "Oldies Music",
        "Folk Music",
        "Documentary",
    ];
    NAMES.get(usize::from(code).checked_sub(1)?).copied()
}

/// A user application (table 16, FIG 0/13); none: not registered.
pub fn application(kind: u16) -> Option<&'static str> {
    Some(match kind {
        0x002 => "slideshow",
        0x004 => "tpeg",
        0x007 => "spi",
        0x009 => "dmb",
        0x00d => "filecasting",
        0x00e => "fis",
        0x44a => "journaline",
        _ => return None,
    })
}

/// What a group of the FIC tells (EN 300 401, clause 5.2 and 6), and whether radiod reads it.
pub fn group(fig: u8, extension: u8) -> (&'static str, bool) {
    match (fig, extension) {
        (0, 0) => ("ensemble", true),
        (0, 1) => ("subchannels", true),
        (0, 2) => ("services", true),
        (0, 3) => ("packet mode components", false),
        (0, 4) => ("conditional access", false),
        (0, 5) => ("component languages", true),
        (0, 6) => ("service linking", false),
        (0, 7) => ("configuration number", false),
        // nothing of use beyond FIG 0/2: the components' numbers within their services
        (0, 8) => ("component definitions", true),
        (0, 9) => ("country, local time offset", true),
        // the exact time: the host's clock is as good
        (0, 10) => ("date and time", true),
        (0, 13) => ("user applications", true),
        (0, 14) => ("packet mode error correction", false),
        (0, 17) => ("programme types", true),
        (0, 18) => ("announcement support", false),
        (0, 19) => ("announcement switching", false),
        (0, 20) => ("component changes", false),
        (0, 21) => ("frequencies", false),
        (0, 24) => ("services of other ensembles", false),
        (1, 0) => ("ensemble label", true),
        (1, 1) => ("service labels", true),
        (1, 4) => ("component labels", true),
        (1, 5) => ("data service labels", false),
        (1, 6) => ("application labels", false),
        (2, _) => ("extended labels", false),
        (6, _) => ("conditional access", false),
        _ => ("unknown", false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countries() {
        assert_eq!(country(0xe4, 0x6200), Some("UA"));
        assert_eq!(country(0xe1, 0xce15), Some("GB"));
        assert_eq!(country(0xe0, 0x10bc), Some("DE"));
        assert_eq!(country(0xe0, 0xd210), Some("DE"));
        assert_eq!(country(0xe2, 0xf201), Some("NO"));
        assert_eq!(country(0xf0, 0x1001), Some("AU"));
        assert_eq!(country(0xe4, 0x4000), None, "not assigned");
        assert_eq!(country(0xe4, 0x0fff), None, "0 is not used");
        assert_eq!(country(0xa0, 0x1000), None);
    }

    #[test]
    fn languages() {
        for (code, iso) in [
            (0x01, "sq"),
            (0x08, "de"),
            (0x09, "en"),
            (0x18, "lv"),
            (0x1b, "hu"),
            (0x20, "pl"),
            (0x22, "ro"),
            (0x2b, "wa"),
            (0x45, "zu"),
            (0x49, "uk"),
            (0x50, "srn"),
            (0x56, "ru"),
            (0x5a, "fa"),
            (0x65, "ko"),
            (0x69, "ja"),
            (0x70, "el"),
            (0x75, "zh"),
            (0x79, "be"),
            (0x7f, "am"),
        ] {
            assert_eq!(language(code), Some(iso), "{code:02x}");
        }
        for code in [0x00, 0x2c, 0x30, 0x40, 0x54, 0x60, 0x80, 0xff] {
            assert_eq!(language(code), None, "{code:02x}");
        }
    }

    #[test]
    fn programmes_and_applications() {
        assert_eq!(programme(0), None);
        assert_eq!(programme(1), Some("News"));
        assert_eq!(programme(10), Some("Pop Music"));
        assert_eq!(programme(20), Some("Religion"));
        assert_eq!(programme(26), Some("National Music"));
        assert_eq!(programme(29), Some("Documentary"));
        assert_eq!(programme(30), None);
        assert_eq!(application(7), Some("spi"));
        assert_eq!(application(3), None);
    }
}
