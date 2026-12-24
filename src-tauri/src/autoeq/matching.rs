//! Normalize once per name. Both scores sort descending; `None` excludes a row.
//! Only a unique best suggestion is safe to show. Search scores are unrelated.

pub(super) fn normalize(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut space = false;
    for c in name.chars() {
        if c.is_alphanumeric() {
            if space && !out.is_empty() {
                out.push(' ');
            }
            out.extend(c.to_lowercase());
            space = false;
        } else if c == '+' {
            // Buds and Buds+ are distinct models.
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str("plus");
            space = true;
        } else {
            space = true;
        }
    }
    out
}

/// Empty input lists everything. Prefer exact, then prefix, then infix matches;
/// allow separate fragments in any order as a fallback.
pub(super) fn search_score(query: &str, candidate: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(0);
    }
    if candidate == query {
        return Some(1000);
    }
    let haystack = candidate.replace(' ', "");
    let needle = query.replace(' ', "");
    let rank = if haystack == needle {
        900
    } else if haystack.starts_with(&needle) {
        800
    } else if candidate
        .split_whitespace()
        .any(|word| word == needle.as_str())
    {
        700
    } else if haystack.contains(&needle) {
        600
    } else if query.split_whitespace().all(|part| haystack.contains(part)) {
        400
    } else {
        return None;
    };
    Some(rank - haystack.len().saturating_sub(needle.len()).min(99) as u32)
}

fn brand(word: &str) -> Option<&str> {
    match word {
        "logi" | "лоджитек" => Some("logitech"),
        "сони" => Some("sony"),
        "сенхайзер" | "зеннхайзер" => Some("sennheiser"),
        "самсунг" => Some("samsung"),
        "logitech" | "sony" | "sennheiser" | "samsung" | "apple" | "bose" | "jbl" | "akg"
        | "beyerdynamic" | "audiotechnica" | "hyperx" | "steelseries" | "razer" | "corsair"
        | "philips" | "shure" | "beats" | "anker" | "soundcore" | "moondrop" | "koss"
        | "hifiman" | "audeze" | "jabra" | "edifier" | "xiaomi" | "kz" | "1more" | "qcy" => {
            Some(word)
        }
        _ => None,
    }
}

fn identity(name: &str) -> Option<(Option<&str>, String)> {
    let mut words = name.split_whitespace().peekable();
    let mut maker = None;
    let mut model = String::with_capacity(name.len());
    while let Some(word) = words.next() {
        match word {
            // These endpoints identify an interface or virtual mixer, not its load.
            "realtek" | "dac" | "цап" | "sonar" | "virtual" | "voicemeeter" | "hdmi"
            | "handsfree" | "ag" | "hfp" | "микрофон" | "microphone" => return None,
            "headphones"
            | "headphone"
            | "headset"
            | "earphones"
            | "speakers"
            | "speaker"
            | "наушники"
            | "головные"
            | "телефоны"
            | "гарнитура"
            | "динамики"
            | "стерео"
            | "stereo"
            | "bluetooth"
            | "device"
            | "устройство"
            | "звуковое"
            | "gaming"
            | "game" => continue,
            "audio" if words.peek() != Some(&"technica") => continue,
            // Windows may prepend an endpoint number: Headphones (2- WH-1000XM4).
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"
                if model.is_empty() && maker.is_none() && words.peek().is_some() =>
            {
                continue
            }
            _ => {}
        }
        if model.is_empty() {
            let found = match (word, words.peek().copied()) {
                ("hyper", Some("x")) => {
                    words.next();
                    Some("hyperx")
                }
                ("audio", Some("technica")) => {
                    words.next();
                    Some("audiotechnica")
                }
                ("steel", Some("series")) => {
                    words.next();
                    Some("steelseries")
                }
                _ => brand(word),
            };
            if let Some(found) = found {
                if maker.is_some() && maker != Some(found) {
                    return None;
                }
                maker = Some(found);
                continue;
            }
        }
        // Keep separate numbers distinct (e.g. model 7, generation 2 vs 72).
        if model.ends_with(|c: char| c.is_ascii_digit())
            && word.starts_with(|c: char| c.is_ascii_digit())
        {
            model.push(' ');
        }
        model.push_str(word);
    }
    // G435 is wireless-only. Other families may have distinct wired tunings.
    if matches!(
        model.as_str(),
        "g435wireless" | "g435lightspeed" | "g435lightspeedwireless"
    ) {
        model.truncate(4);
    }
    // Keep variant words, including wireless, Pro, Max, SE and generation numbers.
    // Without digits require a recognizable family, never just a brand or suffix.
    let numbered = model
        .as_bytes()
        .windows(2)
        .any(|pair| pair.iter().all(u8::is_ascii_digit))
        && model.chars().any(char::is_alphabetic);
    let named = [
        "airpods",
        "galaxybuds",
        "quietcomfort",
        "cloud",
        "arctis",
        "kraken",
        "blackshark",
        "gprox",
        "momentum",
        "freebuds",
        "pixelbuds",
        "portapro",
        "tune",
        "elite",
        "liberty",
        "barracuda",
        "major",
    ]
    .iter()
    .any(|&family| model.starts_with(family));
    (numbered || named).then_some((maker, model))
}

/// Require the entire model. A missing maker is weaker than two matching makers.
pub(super) fn suggestion_score(device: &str, candidate: &str) -> Option<u32> {
    let (left, a) = identity(device)?;
    let (right, b) = identity(candidate)?;
    if a != b {
        return None;
    }
    match (left, right) {
        (Some(x), Some(y)) if x != y => None,
        (Some(_), Some(_)) => Some(100),
        _ => Some(80),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suggest(device: &str, candidate: &str) -> Option<u32> {
        suggestion_score(&normalize(device), &normalize(candidate))
    }

    #[test]
    fn windows_names_and_model_boundaries() {
        for (device, candidate) in [
            ("G435 LIGHTSPEED Wireless Gaming Headset", "Logitech G435"),
            (
                "Наушники (2- Logitech G435 Gaming Headset)",
                "Logitech G 435",
            ),
            ("Headphones (WH-1000XM4 Stereo)", "Sony WH1000XM4"),
            ("Головные телефоны (Сони WF‑1000XM5)", "Sony WF 1000 XM5"),
            ("Sennheiser HD 560S", "HD560S"),
            ("Headphones (Beyerdynamic DT-770 Pro)", "DT 770 Pro"),
            ("Audio-Technica ATH-M50x", "ATH M50X"),
            ("Динамики (HyperX Cloud II)", "Hyper X Cloud II"),
            ("SteelSeries Arctis 7 Game", "Steel Series Arctis 7"),
            ("Гарнитура (AirPods Pro)", "Apple AirPods Pro"),
            ("Galaxy Buds+ (Stereo)", "Samsung Galaxy Buds Plus"),
            ("Bose QuietComfort 35 II", "QuietComfort 35 II"),
            ("Headset (Razer BlackShark V2)", "Razer BlackShark V2"),
            ("JBL Tune 760NC", "JBL TUNE760NC"),
        ] {
            assert!(
                suggest(device, candidate).is_some(),
                "{device} / {candidate}"
            );
        }
    }

    #[test]
    fn nearby_models_are_unsafe_even_when_search_would_find_them() {
        for (device, candidate) in [
            ("G435", "Logitech G432"),
            ("G435", "Logitech G4350"),
            ("Sony WH-1000XM4", "Sony WH-1000XM5"),
            ("WF-1000XM4", "WH-1000XM4"),
            ("AirPods Pro", "Apple AirPods Max"),
            ("AirPods Pro 2", "AirPods Pro"),
            ("Galaxy Buds+", "Galaxy Buds"),
            ("HyperX Cloud II Wireless", "HyperX Cloud II"),
            ("Bose QuietComfort 35 II", "QuietComfort 35"),
            ("Arctis 7 2", "Arctis 72"),
            ("Sony HD600", "Sennheiser HD600"),
        ] {
            assert_eq!(suggest(device, candidate), None, "{device} / {candidate}");
        }
    }

    #[test]
    fn transport_and_brand_alone_cannot_identify_headphones() {
        for name in [
            "",
            "---",
            "Logitech",
            "HyperX",
            "Headphones (Sony)",
            "USB Audio Device",
            "Динамики (Realtek High Definition Audio)",
            "Realtek ALC1220",
            "FiiO K11 DAC",
            "SteelSeries Sonar - Arctis 7",
            "WH-1000XM4 Hands-Free AG Audio",
        ] {
            // Even an identical catalog label cannot establish the connected model.
            assert_eq!(suggest(name, name), None, "{name}");
        }
        assert_eq!(suggest("Logitech", "Logitech G435"), None);
        assert!(
            suggest("Sony WH1000XM4", "Sony WH1000XM4") > suggest("Sony WH1000XM4", "WH1000XM4")
        );
    }

    #[test]
    fn search_keeps_fragments_and_prefers_precise_matches() {
        let score = |q: &str, c: &str| search_score(&normalize(q), &normalize(c));
        assert_eq!(
            normalize("  НАУШНИКИ — WH-1000XM4! "),
            "наушники wh 1000xm4"
        );
        assert_eq!(score("", "Sony"), Some(0));
        assert!(score("xm4 son", "Sony WH-1000XM4").is_some());
        assert!(score("g43", "Logitech G 435").is_some());
        assert!(score("hd6", "Sennheiser HD 600").is_some());
        assert_eq!(score("g435", "Logitech G432"), None);
        assert!(score("HD 600", "HD 600") > score("HD 600", "HD 600 Pro"));
        assert!(score("HD600", "HD 600") > score("HD600", "Sennheiser HD 600"));
    }
}
