// Shared by catalogue ranking and the local library filter.
const latin = Object.fromEntries(
  [...'абвгдеёжзийклмнопрстуфхцчшщъыьэюя'].map((key, i) => [
    key,
    'a b v g d e yo zh z i y k l m n o p r s t u f h ts ch sh sch _ y _ e yu ya'
      .split(' ')
      [i].replace('_', ''),
  ]),
);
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
export function searchTerms(value) {
  const q = value.trim(),
    roman = transliterate(q);
  const variants = new Set([q]);
  if (q.length >= 3 && roman !== q.toLowerCase()) variants.add(roman);
  if (/^[a-z]{3,24}$/.test(roman) && /[a-z]i[a-z]/.test(roman))
    variants.add(roman.replace(/(?<=[a-z])i(?=[a-z])/g, '1'));
  return [...variants];
}

// Map the same physical keys on standard English and Russian keyboards.
const englishKeys = "qwertyuiop[]asdfghjkl;'zxcvbnm,.";
const russianKeys = 'йцукенгшщзхъфывапролджэячсмитьбю';
export function alternateLayout(value) {
  const q = String(value).trim().toLowerCase();
  const latin = /[a-z]/.test(q);
  if (latin === /[а-яё]/.test(q) || q.replace(/[^а-яa-z]/g, '').length < 3) return '';
  const [from, to] = latin ? [englishKeys, russianKeys] : [russianKeys, englishKeys];
  return [...q].map((c) => to[from.indexOf(c)] ?? c).join('');
}

export function libraryMatcher(query) {
  const q = String(query || '')
    .trim()
    .toLowerCase();
  if (!q) return () => true;
  const keys = [...new Set([artistKey(q), artistKey(alternateLayout(q))].filter(Boolean))];
  return (...fields) =>
    fields.some((value) => {
      if (!value) return false;
      const raw = String(value).toLowerCase();
      if (raw.includes(q)) return true;
      const key = artistKey(raw);
      return keys.some((k) => key.includes(k));
    });
}
