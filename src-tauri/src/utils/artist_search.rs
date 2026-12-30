use once_cell::sync::Lazy;
use regex::Regex;
use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

static MADKID_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?iu)м[еэа]д[\s-]*кид").unwrap());
static MULTI_SPACE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").unwrap());
static DASH_UNDER_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[-_]+").unwrap());
static CYR_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)[а-яё]").unwrap());
static LAT_3_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)[a-z]{3,}").unwrap());
static WQX_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)[wqx]").unwrap());
static RU_TRANSLIT_HINT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:zh|sh|ch|kh|ts|ya|yu|yo|iy|oy|ey|sk|ov|ev|na|ka|va|ko|go|li|ni|ra|la|ta|da|ma|pa|ba|sa|za)").unwrap()
});

const ALIAS_PHRASES: &[(&str, &str)] = &[
    ("биг бейби тейп", "Big Baby Tape"),
    ("биг бэйби тейп", "Big Baby Tape"),
    ("ббт", "Big Baby Tape"),
    ("кизару", "kizaru"),
    ("ог буда", "OG Buda"),
    ("оджи буда", "OG Buda"),
    ("фараон", "PHARAOH"),
    ("макан", "MACAN"),
    ("френдли таг", "FRIENDLY THUG 52 NGG"),
    ("алблак", "ALBLAK 52"),
    ("айсгергерт", "ICEGERGERT"),
    ("мэдкид", "madk1d"),
    ("медкид", "madk1d"),
    ("мадкид", "madk1d"),
    ("мэд кид", "madk1d"),
    ("мед кид", "madk1d"),
    ("мад кид", "madk1d"),
    ("кай ангел", "Kai Angel"),
    ("найн майс", "9mice"),
    ("9майс", "9mice"),
    ("майот", "MAYOT"),
    ("сода лав", "SODA LUV"),
    ("бушидо жо", "BUSHIDO ZHO"),
    ("салуки", "SALUKI"),
    ("маркул", "Markul"),
    ("федук", "FEDUK"),
    ("обладает", "OBLADAET"),
    ("оксимирон", "Oxxxymiron"),
    ("нойз мс", "Noize MC"),
    ("нойз эмси", "Noize MC"),
    ("ти фест", "T-Fest"),
    ("т фест", "T-Fest"),
    ("гон флад", "GONE.Fludd"),
    ("гон фладд", "GONE.Fludd"),
    ("фладд", "GONE.Fludd"),
    ("айспик", "IC3PEAK"),
    ("мияги", "Miyagi"),
    ("моргенштерн", "Morgenshtern"),
    ("инстасамка", "INSTASAMKA"),
    ("зиверт", "Zivert"),
    ("анна асти", "ANNA ASTI"),
    ("артик и асти", "Artik & Asti"),
    ("хаммали и наваи", "HammAli & Navai"),
    ("хаммали", "HammAli & Navai"),
    ("рауф и фаик", "Rauf & Faik"),
    ("джони", "JONY"),
    ("джа халиб", "Jah Khalib"),
    ("слава марлоу", "SLAVA MARLOW"),
    ("токсис", "Toxi$"),
    ("крим сода", "Cream Soda"),
    ("дврст", "DVRST"),
    ("скалли милано", "Scally Milano"),
    ("аглистефан", "uglystephan"),
    ("херонвотер", "Heronwater"),
    ("пятерка", "5opka"),
    ("пятёрка", "5opka"),
    ("серочка", "Sero4ka"),
    ("киш", "Король и Шут"),
    ("lsp", "ЛСП"),
    ("skriptonit", "Скриптонит"),
    ("basta", "Баста"),
    ("kino", "Кино"),
    ("zemfira", "Земфира"),
    ("splin", "Сплин"),
    ("zveri", "Звери"),
    ("bi 2", "Би-2"),
    ("bi2", "Би-2"),
    ("nervy", "Нервы"),
    ("kishlak", "Кишлак"),
    ("monetochka", "Монеточка"),
    ("dora", "Дора"),
    ("platina", "Платина"),
    ("haski", "Хаски"),
    ("eldzhey", "Элджей"),
    ("maks korzh", "Макс Корж"),
    ("max korzh", "Макс Корж"),
    ("egor krid", "Егор Крид"),
    ("egor creed", "Егор Крид"),
    ("tri dnya dozhdya", "Три дня дождя"),
    ("mumiy troll", "Мумий Тролль"),
    ("poshlaya molli", "Пошлая Молли"),
    ("ruki vverh", "Руки Вверх"),
    ("korol i shut", "Король и Шут"),
    ("dayte tank", "Дайте танк (!)"),
    ("moya mishel", "Моя Мишель"),
    ("polina gagarina", "Полина Гагарина"),
    ("mari kraymbreri", "Мари Краймбрери"),
    ("ivan dorn", "Иван Дорн"),
    ("mot", "Мот"),
    ("elka", "Ёлка"),
    ("yolka", "Ёлка"),
];

const CYR_MULTI: &[(&str, &str)] = &[
    ("shch", "щ"),
    ("sch", "щ"),
    ("zh", "ж"),
    ("kh", "х"),
    ("ts", "ц"),
    ("ch", "ч"),
    ("sh", "ш"),
    ("yo", "е"),
    ("yu", "ю"),
    ("ya", "я"),
    ("ye", "е"),
];

pub fn fold_yo(value: &str) -> String {
    value.replace('ё', "е").replace('Ё', "Е")
}

pub fn to_cyrillic(value: &str) -> String {
    let raw = value.to_lowercase();
    if !raw.chars().any(|c| c.is_ascii_lowercase()) || CYR_RE.is_match(&raw) {
        return String::new();
    }
    let mut out = String::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        let rest = &raw[i..];
        let mut matched = false;
        for (lat, cyr) in CYR_MULTI {
            if rest.starts_with(lat) {
                out.push_str(cyr);
                i += lat.len();
                matched = true;
                break;
            }
        }
        if matched {
            continue;
        }
        let ch = rest.chars().next().unwrap();
        let mapped = match ch {
            'a' => 'а',
            'b' => 'б',
            'v' => 'в',
            'g' => 'г',
            'd' => 'д',
            'e' => 'е',
            'z' => 'з',
            'i' => 'и',
            'y' | 'j' => 'й',
            'k' | 'c' => 'к',
            'l' => 'л',
            'm' => 'м',
            'n' => 'н',
            'o' => 'о',
            'p' => 'п',
            'r' => 'р',
            's' => 'с',
            't' => 'т',
            'u' => 'у',
            'f' => 'ф',
            'h' => 'х',
            other => other,
        };
        out.push(mapped);
        i += ch.len_utf8();
        let _ = bytes;
    }
    out
}

pub fn resolve_alias(value: &str) -> String {
    let folded = fold_yo(value.trim()).to_lowercase();
    let dashed = DASH_UNDER_RE.replace_all(&folded, " ");
    let clean = MULTI_SPACE_RE.replace_all(&dashed, " ").trim().to_string();
    if clean.is_empty() {
        return String::new();
    }
    for (alias, canonical) in ALIAS_PHRASES {
        let alias_fold = fold_yo(alias);
        if clean == alias_fold {
            return (*canonical).to_string();
        }
        let prefix = format!("{alias_fold} ");
        if let Some(rest) = clean.strip_prefix(&prefix) {
            return format!("{canonical} {rest}");
        }
        let suffix = format!(" {alias_fold}");
        if let Some(rest) = clean.strip_suffix(&suffix) {
            return format!("{rest} {canonical}");
        }
    }
    String::new()
}

pub fn transliterate(value: &str) -> String {
    let lower = value.to_lowercase();
    let replaced = MADKID_RE.replace_all(&lower, "madkid");
    let mut out = String::with_capacity(replaced.len());
    for c in replaced.chars() {
        let s = match c {
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "g",
            'д' => "d",
            'е' => "e",
            'ё' => "yo",
            'ж' => "zh",
            'з' => "z",
            'и' => "i",
            'й' => "y",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' => "u",
            'ф' => "f",
            'х' => "h",
            'ц' => "ts",
            'ч' => "ch",
            'ш' => "sh",
            'щ' => "sch",
            'ъ' | 'ь' => "",
            'ы' => "y",
            'э' => "e",
            'ю' => "yu",
            'я' => "ya",
            other => {
                out.push(other);
                continue;
            }
        };
        out.push_str(s);
    }
    out
}

pub fn artist_key(value: &str) -> String {
    let tr: String = transliterate(&fold_yo(value))
        .nfkd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect();
    let chars: Vec<char> = tr.chars().collect();
    let mut out = String::with_capacity(chars.len());
    for i in 0..chars.len() {
        let ch = chars[i];
        let prev_alpha = i > 0 && chars[i - 1].is_ascii_lowercase();
        let next_alpha_or_end = i + 1 >= chars.len() || chars[i + 1].is_ascii_lowercase();
        let mapped = if prev_alpha && next_alpha_or_end {
            match ch {
                '1' => 'i',
                '0' => 'o',
                '3' => 'e',
                other => other,
            }
        } else {
            ch
        };
        if mapped.is_alphanumeric() {
            out.push(mapped);
        }
    }
    out
}

pub fn edit_distance(a: &str, b: &str, max_dist: usize) -> usize {
    if a == b {
        return 0;
    }
    let ca: Vec<char> = a.chars().collect();
    let cb: Vec<char> = b.chars().collect();
    let la = ca.len();
    let lb = cb.len();
    if la.abs_diff(lb) > max_dist {
        return max_dist + 1;
    }
    if la == 0 {
        return lb;
    }
    if lb == 0 {
        return la;
    }

    let mut prev2 = vec![0usize; lb + 1];
    let mut prev: Vec<usize> = (0..=lb).collect();
    let mut curr = vec![0usize; lb + 1];

    for i in 1..=la {
        curr[0] = i;
        let mut row_min = i;
        let a_ch = ca[i - 1];
        for j in 1..=lb {
            let b_ch = cb[j - 1];
            let cost = usize::from(a_ch != b_ch);
            let mut val = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a_ch == cb[j - 2] && ca[i - 2] == b_ch {
                val = val.min(prev2[j - 2] + 1);
            }
            curr[j] = val;
            if val < row_min {
                row_min = val;
            }
        }
        if row_min > max_dist {
            return max_dist + 1;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[lb]
}

pub fn search_terms(value: &str) -> Vec<String> {
    let q = value.trim();
    if q.is_empty() {
        return vec![];
    }
    let lower = q.to_lowercase();
    let roman = transliterate(q);
    let mut variants = Vec::new();
    let mut seen = HashSet::new();
    let mut push_unique = |s: String| {
        if !s.is_empty() && variants.len() < 4 && seen.insert(s.clone()) {
            variants.push(s);
        }
    };

    push_unique(q.to_string());
    let alias = resolve_alias(q);
    if !alias.is_empty() && alias.to_lowercase() != lower {
        push_unique(alias.clone());
    }
    let no_yo = fold_yo(q);
    if no_yo != q {
        push_unique(no_yo);
    }
    if q.chars().count() >= 3 && roman != lower {
        push_unique(roman.clone());
    }
    if (3..=24).contains(&roman.len())
        && roman.chars().all(|c| c.is_ascii_lowercase())
        && roman.contains('i')
    {
        let chars: Vec<char> = roman.chars().collect();
        let mut leet = String::with_capacity(roman.len());
        let mut changed = false;
        for idx in 0..chars.len() {
            if chars[idx] == 'i'
                && idx > 0
                && idx + 1 < chars.len()
                && chars[idx - 1].is_ascii_lowercase()
                && chars[idx + 1].is_ascii_lowercase()
            {
                leet.push('1');
                changed = true;
            } else {
                leet.push(chars[idx]);
            }
        }
        if changed {
            push_unique(leet);
        }
    }

    if !CYR_RE.is_match(q)
        && LAT_3_RE.is_match(q)
        && !WQX_RE.is_match(q)
        && RU_TRANSLIT_HINT_RE.is_match(q)
        && alias.is_empty()
    {
        let cyr = to_cyrillic(q);
        if !cyr.is_empty() && cyr != lower {
            push_unique(cyr);
        }
    }

    variants.truncate(4);
    variants
}

pub fn alternate_layout(value: &str) -> String {
    let q = value.trim().to_lowercase();
    let latin_chars = q.chars().any(|c| c.is_ascii_lowercase());
    let cyr_chars = CYR_RE.is_match(&q);
    let letter_count = q
        .chars()
        .filter(|c| c.is_ascii_lowercase() || ('а'..='я').contains(c) || *c == 'ё')
        .count();
    if latin_chars == cyr_chars || letter_count < 3 {
        return String::new();
    }
    let en: Vec<char> = "qwertyuiop[]asdfghjkl;'zxcvbnm,.".chars().collect();
    let ru: Vec<char> = "йцукенгшщзхъфывапролджэячсмитьбю".chars().collect();
    let (from, to) = if latin_chars { (&en, &ru) } else { (&ru, &en) };
    q.chars()
        .map(|c| {
            from.iter()
                .position(|&x| x == c)
                .map(|i| to[i])
                .unwrap_or(c)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_layout_and_aliases() {
        assert_eq!(alternate_layout("rbyj"), "кино");
        assert_eq!(alternate_layout("ЬФВЛШВ"), "madkid");
        assert_eq!(alternate_layout("2024"), "");
        assert_eq!(resolve_alias("мэдкид"), "madk1d");
        assert_eq!(artist_key("madk1d"), "madkid");
    }

    #[test]
    fn artist_key_folds_yo_consistently() {
        assert_eq!(artist_key("тёмный принц"), artist_key("темный принц"));
        assert_eq!(artist_key("Ёлка"), artist_key("Елка"));
        assert_eq!(artist_key("ТЁМНЫЙ ПРИНЦ"), "temnyyprints");
    }
}
