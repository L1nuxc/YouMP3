use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

static BPM_RE_1: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:\bbpm\b|\btempo\b|темп)\s*[:=\-]?\s*(\d{2,3}(?:[.,]\d{1,2})?)").unwrap()
});
static BPM_RE_2: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)(\d{2,3}(?:[.,]\d{1,2})?)\s*bpm\b").unwrap());
static KEY_LABELLED_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:\bkey\b|тональность)\s*[:=\-]?\s*(соль|до|ре|ми|фа|ля|си|[a-g])(?:\s*(диез|бемоль|sharp|flat|[#♯b♭]))?\s*(minor|major|минор|мажор|min|maj|m)?").unwrap()
});
static KEY_EXPLICIT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(соль|до|ре|ми|фа|ля|си|[a-g])(?:\s*(диез|бемоль|sharp|flat|[#♯b♭]))?\s*(minor|major|минор|мажор|min|maj|m)").unwrap()
});

fn note_base(raw: &str) -> Option<&'static str> {
    match raw.to_lowercase().as_str() {
        "c" | "до" => Some("C"),
        "d" | "ре" => Some("D"),
        "e" | "ми" => Some("E"),
        "f" | "фа" => Some("F"),
        "g" | "соль" => Some("G"),
        "a" | "ля" => Some("A"),
        "b" | "си" => Some("B"),
        _ => None,
    }
}

fn normalize_flat(spelling: &str) -> String {
    match spelling {
        "Db" => "C#",
        "D#" => "Eb",
        "Gb" => "F#",
        "G#" => "Ab",
        "A#" => "Bb",
        "Cb" => "B",
        "B#" => "C",
        "Fb" => "E",
        "E#" => "F",
        other => other,
    }
    .to_string()
}

fn is_letter(c: char) -> bool {
    c.is_alphabetic()
}

fn is_digit_dot_comma(c: char) -> bool {
    c.is_ascii_digit() || c == '.' || c == ','
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DescriptionAnalysis {
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bpm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "bpmEvidence")]
    pub bpm_evidence: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "keyEvidence")]
    pub key_evidence: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflicts: Option<Vec<String>>,
}

pub fn description_music(description: &str) -> DescriptionAnalysis {
    let clipped: String = description.chars().take(60000).collect();
    let text: String = clipped
        .nfkc()
        .collect::<String>()
        .replace(['–', '—'], "-");

    let mut bpms: Vec<(f64, String)> = Vec::new();
    for caps in BPM_RE_1.captures_iter(&text) {
        let full = caps.get(0).unwrap();
        let after = text[full.end()..].chars().next();
        if after.map(is_digit_dot_comma).unwrap_or(false) {
            continue;
        }
        if let Some(m1) = caps.get(1) {
            if let Ok(v) = m1.as_str().replace(',', ".").parse::<f64>() {
                if (20.0..=400.0).contains(&v) {
                    bpms.push((v, full.as_str().trim().to_string()));
                }
            }
        }
    }
    for caps in BPM_RE_2.captures_iter(&text) {
        let full = caps.get(0).unwrap();
        let before = text[..full.start()].chars().next_back();
        if before.map(is_digit_dot_comma).unwrap_or(false) {
            continue;
        }
        if let Some(m1) = caps.get(1) {
            if let Ok(v) = m1.as_str().replace(',', ".").parse::<f64>() {
                if (20.0..=400.0).contains(&v) {
                    bpms.push((v, full.as_str().trim().to_string()));
                }
            }
        }
    }

    let mut keys: Vec<(String, Option<String>, String)> = Vec::new();
    for (is_explicit, re) in [(false, &*KEY_LABELLED_RE), (true, &*KEY_EXPLICIT_RE)] {
        for caps in re.captures_iter(&text) {
            let full = caps.get(0).unwrap();
            let before = text[..full.start()].chars().next_back();
            let after = text[full.end()..].chars().next();
            if is_explicit {
                if before.map(|c| is_letter(c) || c.is_numeric()).unwrap_or(false) {
                    continue;
                }
                if after.map(is_letter).unwrap_or(false) {
                    continue;
                }
            } else if after
                .map(|c| is_letter(c) || matches!(c, '#' | '♯' | '♭'))
                .unwrap_or(false)
            {
                continue;
            }
            let m1 = caps.get(1).unwrap().as_str();
            let m2 = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            let m3 = caps.get(3).map(|m| m.as_str());

            if is_explicit {
                if let Some(mode_str) = m3 {
                    if mode_str.eq_ignore_ascii_case("m")
                        && m2.is_empty()
                        && (m1 == m1.to_lowercase() || mode_str == "M")
                    {
                        continue;
                    }
                }
            }

            let Some(base) = note_base(m1) else {
                continue;
            };
            let acc_l = m2.to_lowercase();
            let acc_sym = if matches!(acc_l.as_str(), "#" | "♯" | "sharp" | "диез") {
                "#"
            } else if !acc_l.is_empty() {
                "b"
            } else {
                ""
            };
            let key = normalize_flat(&format!("{base}{acc_sym}"));
            let scale = m3.map(|mode_str| {
                if mode_str == "M" {
                    "major".to_string()
                } else if matches!(
                    mode_str.to_lowercase().as_str(),
                    "minor" | "min" | "минор" | "m"
                ) {
                    "minor".to_string()
                } else {
                    "major".to_string()
                }
            });
            keys.push((key, scale, full.as_str().trim().to_string()));
        }
    }

    let mut result = DescriptionAnalysis {
        source: "description".to_string(),
        ..Default::default()
    };
    let mut conflicts = Vec::new();

    let mut tempo_set: Vec<f64> = Vec::new();
    for (v, _) in &bpms {
        if !tempo_set.iter().any(|x| (*x - *v).abs() < 1e-9) {
            tempo_set.push(*v);
        }
    }
    if tempo_set.len() == 1 {
        result.bpm = Some(tempo_set[0]);
        result.bpm_evidence = Some(bpms[0].1.clone());
    } else if tempo_set.len() > 1 {
        conflicts.push("bpm".to_string());
    }

    let note_set: HashSet<String> = keys.iter().map(|(k, _, _)| k.clone()).collect();
    let scale_set: HashSet<String> = keys.iter().filter_map(|(_, s, _)| s.clone()).collect();
    if note_set.len() == 1 && scale_set.len() <= 1 {
        result.key = note_set.into_iter().next();
        result.scale = scale_set.into_iter().next();
        let evidence = keys
            .iter()
            .find(|(_, s, _)| s.is_some())
            .or_else(|| keys.first())
            .map(|(_, _, e)| e.clone());
        result.key_evidence = evidence;
    } else if note_set.len() > 1 || scale_set.len() > 1 {
        conflicts.push("key".to_string());
    }

    if !conflicts.is_empty() {
        result.conflicts = Some(conflicts);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_description_music_parsing() {
        let a = description_music("BPM: 140\nKey: F# minor");
        assert_eq!(a.bpm, Some(140.0));
        assert_eq!(a.key.as_deref(), Some("F#"));
        assert_eq!(a.scale.as_deref(), Some("minor"));

        let b = description_music("Темп: 92,5\nТональность: фа диез минор");
        assert_eq!(b.bpm, Some(92.5));
        assert_eq!(b.key.as_deref(), Some("F#"));
        assert_eq!(b.scale.as_deref(), Some("minor"));

        let c = description_music("Tempo - 128\nKEY = D♭ MAJOR");
        assert_eq!(c.bpm, Some(128.0));
        assert_eq!(c.key.as_deref(), Some("C#"));
        assert_eq!(c.scale.as_deref(), Some("major"));
    }
}
