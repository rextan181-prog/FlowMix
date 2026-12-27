use crate::models::EqBandConfig;

const MAX_BYTES: usize = 64 * 1024;
const MAX_BANDS: usize = 32;

/// Import static Equalizer APO filters that apply to all channels.
/// Errors refer to physical lines in the original text, including comments.
pub(super) fn parse(text: &str) -> Result<(f32, Vec<EqBandConfig>), String> {
    if text.len() > MAX_BYTES {
        return Err("too_large:0".into());
    }

    let mut preamp = None;
    let mut bands = Vec::new();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (i, raw) in text.lines().enumerate() {
        parse_line(raw, &mut preamp, &mut bands).map_err(|code| format!("{code}:{}", i + 1))?;
    }
    if bands.is_empty() {
        return Err("no_filters:0".into());
    }
    // Some compatible files contain filters only. Give the correction its own
    // headroom even when the profile's automatic preamp is switched off.
    let safe = if preamp.is_some() {
        crate::eq_apo::correction_preamp_db(&bands)
    } else {
        crate::eq_apo::rate_robust_auto_preamp_db(&bands)
    };
    if safe < -48.0 {
        return Err("preamp_range:0".into());
    }
    Ok((preamp.unwrap_or(safe), bands))
}

fn parse_line(
    raw: &str,
    preamp: &mut Option<f32>,
    bands: &mut Vec<EqBandConfig>,
) -> Result<(), &'static str> {
    // Check before stripping comments so a bare CR cannot conceal another command.
    if raw.chars().any(|c| c.is_control() && c != '\t') {
        return Err("syntax");
    }
    let line = raw.split_once('#').map_or(raw, |(s, _)| s).trim_ascii();
    if line.is_empty() {
        return Ok(());
    }
    let (head, body) = line.split_once(':').ok_or("syntax")?;
    let mut head = head.split_ascii_whitespace();
    let command = head.next().ok_or("syntax")?;
    let mut fields = body.split_ascii_whitespace();
    if command.eq_ignore_ascii_case("Preamp") {
        if preamp.is_some() {
            return Err("duplicate_preamp");
        }
        if head.next().is_some() {
            return Err("syntax");
        }
        let value = number(fields.next(), -48.0, 0.0, "preamp_range")?;
        expect(fields.next(), "dB")?;
        if fields.next().is_some() {
            return Err("syntax");
        }
        *preamp = Some(value);
        return Ok(());
    }
    if !command.eq_ignore_ascii_case("Filter") {
        return Err("unsupported_command");
    }
    // AutoEq numbers filters; APO also allows repeated unnumbered Filter: lines.
    // Numbers are labels, never array indices or a reason to reorder the bands.
    if let Some(label) = head.next() {
        if !label.bytes().all(|b| b.is_ascii_digit()) || head.next().is_some() {
            return Err("syntax");
        }
    }

    let state = fields.next().ok_or("syntax")?;
    let off = state.eq_ignore_ascii_case("OFF");
    if !off && !state.eq_ignore_ascii_case("ON") {
        return Err("syntax");
    }
    let kind = match fields.next() {
        None if off => return Ok(()),
        Some(s) if off && s.eq_ignore_ascii_case("None") => {
            if fields.next().is_some() {
                return Err("syntax");
            }
            return Ok(());
        }
        Some(s) if s.eq_ignore_ascii_case("PK") => "PK",
        Some(s) if s.eq_ignore_ascii_case("LSC") => "LSC",
        Some(s) if s.eq_ignore_ascii_case("HSC") => "HSC",
        Some(_) => return Err("unsupported_filter"),
        None => return Err("syntax"),
    };
    expect(fields.next(), "Fc")?;
    let freq_hz = number(fields.next(), 10.0, 22000.0, "frequency_range")?;
    expect(fields.next(), "Hz")?;
    expect(fields.next(), "Gain")?;
    let gain_db = number(fields.next(), -24.0, 24.0, "gain_range")?;
    expect(fields.next(), "dB")?;
    expect(fields.next(), "Q")?;
    let q = number(fields.next(), 0.1, 20.0, "q_range")?;
    if fields.next().is_some() {
        return Err("syntax");
    }
    // Disabled filters still have to parse in full.
    if !off {
        if bands.len() >= MAX_BANDS {
            return Err("too_many_filters");
        }
        bands.push(EqBandConfig {
            kind: kind.to_owned(),
            freq_hz,
            gain_db,
            q,
            enabled: true,
        });
    }
    Ok(())
}

fn expect(token: Option<&str>, keyword: &str) -> Result<(), &'static str> {
    if token.is_some_and(|s| s.eq_ignore_ascii_case(keyword)) {
        Ok(())
    } else {
        Err("syntax")
    }
}

fn number(
    token: Option<&str>,
    min: f64,
    max: f64,
    range_error: &'static str,
) -> Result<f32, &'static str> {
    let token = token.ok_or("syntax")?;
    let unsigned = token.strip_prefix(['+', '-']).unwrap_or(token);
    let (whole, fraction) = unsigned.split_once(['.', ',']).unwrap_or((unsigned, "0"));
    if fraction.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err("invalid_number");
    }
    // Check bounds before conversion to the model's f32, so e.g. 24.0000001
    // cannot round down to an accepted gain. Never clamp or quantize on import.
    let decimal = token.replace(',', ".");
    let value = decimal.parse::<f64>().map_err(|_| "invalid_number")?;
    let underflow = value as f32 == 0.0 && unsigned.bytes().any(|b| matches!(b, b'1'..=b'9'));
    if !value.is_finite() || underflow {
        return Err("invalid_number");
    }
    if !(min..=max).contains(&value) {
        return Err(range_error);
    }
    Ok(value as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAND: &str = "Filter: ON PK Fc 1000 Hz Gain +5.00 dB Q 1.41";

    #[test]
    fn omitted_preamp_protects_high_rate_overlapping_filters() {
        let text = concat!("Filter 1: ON PK Fc 15000 Hz Gain +12 dB Q 2\n",
                           "Filter 2: ON PK Fc 19000 Hz Gain +12 dB Q 2");
        let (preamp, _) = parse(text).unwrap();
        assert!(preamp < -18.57 && preamp > -21.0);
        // Explicit imported attenuation remains the user's preset value.
        // Enabled automatic headroom is a separate runtime safety layer.
        let (explicit, _) = parse(&format!("Preamp: -16 dB\n{text}")).unwrap();
        assert_eq!(explicit, -16.0);
    }

    #[test]
    fn autoeq_with_bom_crlf_and_comments() {
        let (preamp, bands) = parse(concat!(
            "\u{feff}# AutoEq — измерения\r\n\r\n",
            "Preamp: -6.3 dB\r\n",
            "Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\r\n",
            "Filter 2: ON PK Fc 285.75 Hz Gain -2.125 dB Q 1.345 # peak\r\n",
            "Filter 10: ON HSC Fc 10000 Hz Gain 0.0 dB Q 0.70\r\n",
        ))
        .unwrap();
        assert_eq!(preamp, -6.3);
        assert_eq!(bands.len(), 3);
        assert!(bands.iter().all(|b| b.enabled));
        assert_eq!(bands[0].kind, "LSC");
        assert_eq!(bands[1].kind, "PK");
        assert_eq!(bands[2].kind, "HSC");
        assert_eq!(
            (bands[1].freq_hz, bands[1].gain_db, bands[1].q),
            (285.75, -2.125, 1.345)
        );
        assert_eq!(bands[2].gain_db, 0.0);
    }

    #[test]
    fn apo_unnumbered_filters_and_localized_decimals() {
        let text = format!("{BAND}\n\tfilter : on pk  fc  42,5 hz Gain +0,01 DB\tq ,75");
        let (preamp, bands) = parse(&text).unwrap();
        assert!(preamp <= -5.0);
        assert_eq!(bands.len(), 2);
        assert_eq!(bands[0].gain_db, 5.0);
        assert_eq!(bands[1].freq_hz, 42.5);
        assert_eq!(bands[1].gain_db, 0.01);
        assert_eq!(bands[1].q, 0.75);
        assert_eq!(parse(&format!("Preamp: -2,5 dB\n{text}")).unwrap().0, -2.5);
    }

    #[test]
    fn inclusive_limits_are_preserved() {
        let (preamp, bands) = parse(concat!(
            "Preamp: -48 dB\n",
            "Filter 1: ON PK Fc 10 Hz Gain -24 dB Q 0.1\n",
            "Filter 2: ON PK Fc 22000 Hz Gain 24 dB Q 20",
        ))
        .unwrap();
        assert_eq!(preamp, -48.0);
        assert_eq!(
            (bands[0].freq_hz, bands[0].gain_db, bands[0].q),
            (10.0, -24.0, 0.1)
        );
        assert_eq!(
            (bands[1].freq_hz, bands[1].gain_db, bands[1].q),
            (22000.0, 24.0, 20.0)
        );
        assert_eq!(parse(&format!("Preamp: 0 dB\n{BAND}")).unwrap().0, 0.0);
    }

    #[test]
    fn in_range_shelf_can_still_exceed_safe_required_headroom() {
        // A high-Q shelf can resonate well above its nominal +24 dB gain.
        // Individually legal fields do not make a complete preset safe.
        let text = concat!(
            "Preamp: -48 dB\n",
            "Filter 1: ON PK Fc 10 Hz Gain -24 dB Q 0.1\n",
            "Filter 2: ON HSC Fc 22000 Hz Gain 24 dB Q 20",
        );
        assert_eq!(parse(text).unwrap_err(), "preamp_range:0");
    }

    #[test]
    fn rejects_out_of_range_instead_of_clamping() {
        for (from, to, code) in [
            ("1000", "9.999", "frequency_range"),
            ("1000", "22000.0001", "frequency_range"),
            ("+5.00", "-24.01", "gain_range"),
            ("+5.00", "24.0000001", "gain_range"),
            ("1.41", "0,099", "q_range"),
            ("1.41", "20.01", "q_range"),
        ] {
            assert_eq!(
                parse(&BAND.replace(from, to)).unwrap_err(),
                format!("{code}:1")
            );
        }
        for value in ["-48.01", "+0.01"] {
            let text = format!("{BAND}\nPreamp: {value} dB");
            assert_eq!(parse(&text).unwrap_err(), "preamp_range:2");
        }
    }

    #[test]
    fn rejects_non_decimal_or_non_finite_numbers_in_every_field() {
        for bad in [
            "NaN",
            "-inf",
            "+Infinity",
            "1e3",
            "0x1",
            "1,2.3",
            "1..2",
            "--3",
            ".",
            "1,",
            "1_0",
        ] {
            for from in ["1000", "+5.00", "1.41"] {
                assert_eq!(
                    parse(&BAND.replace(from, bad)).unwrap_err(),
                    "invalid_number:1"
                );
            }
            let text = format!("Preamp: {bad} dB\n{BAND}");
            assert_eq!(parse(&text).unwrap_err(), "invalid_number:1");
        }
        for bad in ["9".repeat(400), format!("0.{}1", "0".repeat(400))] {
            assert_eq!(
                parse(&BAND.replace("+5.00", &bad)).unwrap_err(),
                "invalid_number:1"
            );
        }
    }

    #[test]
    fn never_returns_a_partial_preset() {
        for command in [
            "Include",
            "dEvIcE",
            "Channel",
            "Plugin",
            "VSTPlugin",
            "GraphicEQ",
            "Copy",
            "If",
        ] {
            let text = format!("# title\r\n\r\n{BAND}\r\n{command}: anything\r\n{BAND}");
            assert_eq!(parse(&text).unwrap_err(), "unsupported_command:4");
        }
        for kind in ["LS", "HS", "LP", "PEQ", "None"] {
            assert_eq!(
                parse(&BAND.replace("PK", kind)).unwrap_err(),
                "unsupported_filter:1"
            );
        }
        let text = format!("Preamp: -2 dB\n{BAND}\nPREAMP: -2 dB");
        assert_eq!(parse(&text).unwrap_err(), "duplicate_preamp:3");
    }

    #[test]
    fn rejects_trailing_missing_or_ambiguous_fields() {
        for line in [
            "garbage",
            "Filter:",
            "Filter x: OFF",
            "Filter 1 2: OFF",
            "Filter: MAYBE PK",
            "Preamp: -3",
            "Preamp: -3 dB extra",
            "Filter: ON PK Fc 100 Hz Gain 3 dB",
            "Filter: ON PK Fc 100 kHz Gain 3 dB Q 1",
            "# comment\rInclude: file",
            "Filter: ON PK Fc 100 Hz Gain 3 dB Q 1 Q 2",
            "Filter: OFF\0",
        ] {
            let text = format!("{BAND}\n{line}");
            assert_eq!(parse(&text).unwrap_err(), "syntax:2", "{line:?}");
        }
    }

    #[test]
    fn requires_active_filters_and_validates_disabled_ones() {
        for text in [
            "",
            "\u{feff}# title",
            "Preamp: -1 dB",
            "Filter 3: OFF None",
            "Filter: OFF",
        ] {
            assert_eq!(parse(text).unwrap_err(), "no_filters:0");
        }
        let off = BAND.replace("ON", "OFF");
        let text = format!("Filter 1: OFF None\n{off}\n{BAND}");
        assert_eq!(parse(&text).unwrap().1.len(), 1);
        assert_eq!(
            parse(&text.replacen("1000", "NaN", 1)).unwrap_err(),
            "invalid_number:2"
        );
        assert_eq!(
            parse(&format!("{BAND}\nFilter: OFF Include: x")).unwrap_err(),
            "unsupported_filter:2"
        );
    }

    #[test]
    fn limits_active_count_and_original_utf8_bytes() {
        let full = format!("Filter: OFF\n{}", format!("{BAND}\n").repeat(32).replace("+5.00", "-0.50"));
        assert_eq!(parse(&full).unwrap().1.len(), 32);
        assert_eq!(
            parse(&format!("{full}{BAND}")).unwrap_err(),
            "too_many_filters:34"
        );

        let mut text = format!("\u{feff}{BAND}\n#é");
        text.push_str(&"x".repeat(MAX_BYTES - text.len()));
        assert!(parse(&text).is_ok());
        text.push('x');
        assert_eq!(parse(&text).unwrap_err(), "too_large:0");
    }

    #[test]
    fn rejects_stacked_boosts_beyond_the_preamp_range() {
        let loud = format!("{BAND}\n").repeat(10);
        assert_eq!(parse(&loud).unwrap_err(), "preamp_range:0");
        assert_eq!(parse(&format!("Preamp: 0 dB\n{loud}")).unwrap_err(), "preamp_range:0");
    }
}
