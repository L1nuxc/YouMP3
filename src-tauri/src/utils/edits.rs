use crate::utils::now_ms;
use serde::{Deserialize, Serialize};

const VALID_KEYS: &[&str] = &[
    "C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualCorrection {
    pub bpm: f64,
    pub key: String,
    pub scale: String,
    pub confirmed: bool,
    pub updated: i64,
}

pub fn correction(body: &serde_json::Value) -> Result<ManualCorrection, String> {
    let bpm = body
        .get("bpm")
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
        })
        .unwrap_or(f64::NAN);
    if !bpm.is_finite() || !(20.0..=400.0).contains(&bpm) {
        return Err("BPM: от 20 до 400.".to_string());
    }
    let key = body.get("key").and_then(|v| v.as_str()).unwrap_or("");
    let scale = body.get("scale").and_then(|v| v.as_str()).unwrap_or("");
    if !VALID_KEYS.contains(&key) || !matches!(scale, "major" | "minor") {
        return Err("Выберите тональность и лад.".to_string());
    }
    Ok(ManualCorrection {
        bpm: (bpm * 100.0).round() / 100.0,
        key: key.to_string(),
        scale: scale.to_string(),
        confirmed: true,
        updated: now_ms(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_correction_validation() {
        let ok = correction(&json!({"bpm": 148, "key": "Eb", "scale": "minor"})).unwrap();
        assert!(ok.confirmed);
        assert_eq!(ok.bpm, 148.0);
        assert!(correction(&json!({"bpm": 0, "key": "C", "scale": "major"})).is_err());
        assert!(correction(&json!({"bpm": 120, "key": "X", "scale": "minor"})).is_err());
    }
}
