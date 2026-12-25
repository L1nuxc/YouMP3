// Shared by catalogue search, ranking and the local library filter.
const latin = Object.fromEntries(
  [...'абвгдеёжзийклмнопрстуфхцчшщъыьэюя'].map((key, i) => [
    key,
    'a b v g d e yo zh z i y k l m n o p r s t u f h ts ch sh sch _ y _ e yu ya'
      .split(' ')
      [i].replace('_', ''),
  ]),
);

// Popular Russian-scene phonetic aliases (Cyrillic <-> canonical Latin/stylized names).
const ALIAS_PHRASES = [
  ['биг бейби тейп', 'Big Baby Tape'],
  ['биг бэйби тейп', 'Big Baby Tape'],
  ['ббт', 'Big Baby Tape'],
  ['кизару', 'kizaru'],
  ['ог буда', 'OG Buda'],
  ['оджи буда', 'OG Buda'],
  ['фараон', 'PHARAOH'],
  ['макан', 'MACAN'],
  ['френдли таг', 'FRIENDLY THUG 52 NGG'],
  ['алблак', 'ALBLAK 52'],
  ['айсгергерт', 'ICEGERGERT'],
  ['мэдкид', 'madk1d'],
  ['медкид', 'madk1d'],
  ['мадкид', 'madk1d'],
  ['мэд кид', 'madk1d'],
  ['мед кид', 'madk1d'],
  ['мад кид', 'madk1d'],
  ['кай ангел', 'Kai Angel'],
  ['найн майс', '9mice'],
  ['9майс', '9mice'],
  ['майот', 'MAYOT'],
  ['сода лав', 'SODA LUV'],
  ['бушидо жо', 'BUSHIDO ZHO'],
  ['салуки', 'SALUKI'],
  ['маркул', 'Markul'],
  ['федук', 'FEDUK'],
  ['обладает', 'OBLADAET'],
  ['оксимирон', 'Oxxxymiron'],
  ['нойз мс', 'Noize MC'],
  ['нойз эмси', 'Noize MC'],
  ['ти фест', 'T-Fest'],
  ['т фест', 'T-Fest'],
  ['гон флад', 'GONE.Fludd'],
  ['гон фладд', 'GONE.Fludd'],
  ['фладд', 'GONE.Fludd'],
  ['айспик', 'IC3PEAK'],
  ['мияги', 'Miyagi'],
  ['моргенштерн', 'Morgenshtern'],
  ['инстасамка', 'INSTASAMKA'],
  ['зиверт', 'Zivert'],
  ['анна асти', 'ANNA ASTI'],
  ['артик и асти', 'Artik & Asti'],
  ['хаммали и наваи', 'HammAli & Navai'],
  ['хаммали', 'HammAli & Navai'],
  ['рауф и фаик', 'Rauf & Faik'],
  ['джони', 'JONY'],
  ['джа халиб', 'Jah Khalib'],
  ['слава марлоу', 'SLAVA MARLOW'],
  ['токсис', 'Toxi$'],
  ['крим сода', 'Cream Soda'],
  ['дврст', 'DVRST'],
  ['скалли милано', 'Scally Milano'],
  ['аглистефан', 'uglystephan'],
  ['херонвотер', 'Heronwater'],
  ['пятерка', '5opka'],
  ['пятёрка', '5opka'],
  ['серочка', 'Sero4ka'],
  ['киш', 'Король и Шут'],
  ['lsp', 'ЛСП'],
  ['skriptonit', 'Скриптонит'],
  ['basta', 'Баста'],
  ['kino', 'Кино'],
  ['zemfira', 'Земфира'],
  ['splin', 'Сплин'],
  ['zveri', 'Звери'],
  ['bi 2', 'Би-2'],
  ['bi2', 'Би-2'],
  ['nervy', 'Нервы'],
  ['kishlak', 'Кишлак'],
  ['monetochka', 'Монеточка'],
  ['dora', 'Дора'],
  ['platina', 'Платина'],
  ['haski', 'Хаски'],
  ['eldzhey', 'Элджей'],
  ['maks korzh', 'Макс Корж'],
  ['max korzh', 'Макс Корж'],
  ['egor krid', 'Егор Крид'],
  ['egor creed', 'Егор Крид'],
  ['tri dnya dozhdya', 'Три дня дождя'],
  ['mumiy troll', 'Мумий Тролль'],
  ['poshlaya molli', 'Пошлая Молли'],
  ['ruki vverh', 'Руки Вверх'],
  ['korol i shut', 'Король и Шут'],
  ['dayte tank', 'Дайте танк (!)'],
  ['moya mishel', 'Моя Мишель'],
  ['polina gagarina', 'Полина Гагарина'],
  ['mari kraymbreri', 'Мари Краймбрери'],
  ['ivan dorn', 'Иван Дорн'],
  ['mot', 'Мот'],
  ['elka', 'Ёлка'],
  ['yolka', 'Ёлка'],
];

const CYR_MULTI = [
  ['shch', 'щ'],
  ['sch', 'щ'],
  ['zh', 'ж'],
  ['kh', 'х'],
  ['ts', 'ц'],
  ['ch', 'ч'],
  ['sh', 'ш'],
  ['yo', 'е'],
  ['yu', 'ю'],
  ['ya', 'я'],
  ['ye', 'е'],
];

const CYR_SINGLE = {
  a: 'а',
  b: 'б',
  v: 'в',
  g: 'г',
  d: 'д',
  e: 'е',
  z: 'з',
  i: 'и',
  y: 'й',
  j: 'й',
  k: 'к',
  l: 'л',
  m: 'м',
  n: 'н',
  o: 'о',
  p: 'п',
  r: 'р',
  s: 'с',
  t: 'т',
  u: 'у',
  f: 'ф',
  h: 'х',
  c: 'к',
};

export function toCyrillic(value) {
  const raw = String(value || '').toLowerCase();
  if (!/[a-z]/.test(raw) || /[а-яё]/.test(raw)) return '';
  let out = '';
  for (let i = 0; i < raw.length;) {
    let matched = false;
    for (const [lat, cyr] of CYR_MULTI) {
      if (raw.startsWith(lat, i)) {
        out += cyr;
        i += lat.length;
        matched = true;
        break;
      }
    }
    if (matched) continue;
    const ch = raw[i];
    out += CYR_SINGLE[ch] ?? ch;
    i++;
  }
  return out;
}

export function foldYo(value) {
  return String(value || '')
    .replace(/ё/g, 'е')
    .replace(/Ё/g, 'Е');
}

export function resolveAlias(value) {
  const clean = foldYo(
    String(value || '')
      .trim()
      .toLowerCase(),
  )
    .replace(/[-_]+/g, ' ')
    .replace(/\s+/g, ' ');
  if (!clean) return '';
  for (const [alias, canonical] of ALIAS_PHRASES) {
    const aliasFold = foldYo(alias);
    if (clean === aliasFold) return canonical;
    if (clean.startsWith(aliasFold + ' ')) {
      return canonical + ' ' + clean.slice(aliasFold.length + 1);
    }
    if (clean.endsWith(' ' + aliasFold)) {
      return clean.slice(0, clean.length - aliasFold.length - 1) + ' ' + canonical;
    }
  }
  return '';
}

export function transliterate(value) {
  return String(value)
    .toLowerCase()
    .replace(/м[еэа]д[\s-]*кид/gu, 'madkid')
    .replace(/[а-яё]/gu, (c) => latin[c]);
}

export function artistKey(value) {
  return transliterate(value)
    .normalize('NFKD')
    .replace(/\p{M}/gu, '')
    .replace(/(?<=[a-z])[103](?=[a-z]|$)/g, (d) => ({ 1: 'i', 0: 'o', 3: 'e' })[d])
    .replace(/[^\p{L}\p{N}]/gu, '');
}

export function editDistance(a, b, maxDist = 2) {
  if (a === b) return 0;
  const la = a.length;
  const lb = b.length;
  if (Math.abs(la - lb) > maxDist) return maxDist + 1;
  if (!la) return lb;
  if (!lb) return la;

  let prev2 = new Array(lb + 1).fill(0);
  let prev = Array.from({ length: lb + 1 }, (_, i) => i);
  let curr = new Array(lb + 1).fill(0);

  for (let i = 1; i <= la; i++) {
    curr[0] = i;
    let rowMin = i;
    const ca = a[i - 1];
    for (let j = 1; j <= lb; j++) {
      const cb = b[j - 1];
      const cost = ca === cb ? 0 : 1;
      let val = Math.min(prev[j] + 1, curr[j - 1] + 1, prev[j - 1] + cost);
      if (i > 1 && j > 1 && ca === b[j - 2] && a[i - 2] === cb) {
        val = Math.min(val, prev2[j - 2] + 1);
      }
      curr[j] = val;
      if (val < rowMin) rowMin = val;
    }
    if (rowMin > maxDist) return maxDist + 1;
    [prev2, prev, curr] = [prev, curr, prev2];
  }
  return prev[lb];
}

export function searchTerms(value) {
  const q = String(value || '').trim();
  if (!q) return [];
  const lower = q.toLowerCase();
  const roman = transliterate(q);
  const variants = new Set([q]);

  const alias = resolveAlias(q);
  if (alias && alias.toLowerCase() !== lower) {
    variants.add(alias);
  }

  const noYo = foldYo(q);
  if (noYo !== q) {
    variants.add(noYo);
  }

  if (q.length >= 3 && roman !== lower) {
    variants.add(roman);
  }

  if (/^[a-z]{3,24}$/.test(roman) && /[a-z]i[a-z]/.test(roman)) {
    variants.add(roman.replace(/(?<=[a-z])i(?=[a-z])/g, '1'));
  }

  // If user typed Latin transliteration of Russian (and no alias already provided Cyrillic), add Cyrillic form
  if (
    !/[а-яё]/i.test(q) &&
    /[a-z]{3,}/i.test(q) &&
    !/[wqx]/i.test(q) &&
    /(?:zh|sh|ch|kh|ts|ya|yu|yo|iy|oy|ey|sk|ov|ev|na|ka|va|ko|go|li|ni|ra|la|ta|da|ma|pa|ba|sa|za)/i.test(
      q,
    ) &&
    !alias
  ) {
    const cyr = toCyrillic(q);
    if (cyr && cyr !== lower && variants.size < 4) {
      variants.add(cyr);
    }
  }

  return [...variants].slice(0, 4);
}

// Map the same physical keys on standard English and Russian keyboards.
const englishKeys = "qwertyuiop[]asdfghjkl;'zxcvbnm,.";
const russianKeys = 'йцукенгшщзхъфывапролджэячсмитьбю';
export function alternateLayout(value) {
  const q = String(value).trim().toLowerCase();
  const latinChars = /[a-z]/.test(q);
  if (latinChars === /[а-яё]/.test(q) || q.replace(/[^а-яa-z]/g, '').length < 3) return '';
  const [from, to] = latinChars ? [englishKeys, russianKeys] : [russianKeys, englishKeys];
  return [...q].map((c) => to[from.indexOf(c)] ?? c).join('');
}

export function libraryMatcher(query) {
  const q = foldYo(
    String(query || '')
      .trim()
      .toLowerCase(),
  );
  if (!q) return () => true;
  const alias = resolveAlias(q);
  const alt = alternateLayout(q);
  const cyr = toCyrillic(q);
  const rawVariants = [...new Set([q, alias.toLowerCase(), alt, cyr].filter(Boolean))];
  const keys = [...new Set(rawVariants.map((v) => artistKey(v)).filter(Boolean))];
  const qTokens = q.split(/\s+/).filter((t) => t.length >= 2);

  return (...fields) => {
    const texts = fields.filter(Boolean).map((v) => foldYo(String(v).toLowerCase()));
    if (!texts.length) return false;
    for (const raw of texts) {
      if (rawVariants.some((v) => raw.includes(v))) return true;
      const key = artistKey(raw);
      if (keys.some((k) => key.includes(k))) return true;
    }
    if (qTokens.length > 1) {
      const combined = texts.join(' ');
      const combinedKey = artistKey(combined);
      const combinedTokens = combined.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
      const allMatched = qTokens.every((tok) => {
        const tk = artistKey(tok);
        if (combined.includes(tok) || (tk && combinedKey.includes(tk))) return true;
        if (tok.length >= 5) {
          return combinedTokens.some((ct) => editDistance(tok, ct, 1) <= 1);
        }
        return false;
      });
      if (allMatched) return true;
    } else if (q.length >= 5) {
      const combinedTokens = texts
        .join(' ')
        .split(/[^\p{L}\p{N}]+/u)
        .filter(Boolean);
      if (combinedTokens.some((ct) => editDistance(q, ct, 1) <= 1)) return true;
    }
    return false;
  };
}
