/** What stands in a person's picture: the first letters of their first and
 *  last name, or of the only one they gave. */
export function initials(name: string): string {
  const words = name.trim().split(/\s+/).filter((w) => w.length > 0);
  const picked = words.length > 1 ? [words[0], words[words.length - 1]] : words;
  // By character and not by code unit, which would cut some letters in half.
  return picked.map((w) => [...w][0].toLocaleUpperCase()).join("") || "?";
}
