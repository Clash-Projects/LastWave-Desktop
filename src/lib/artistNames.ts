// shortcut: only well-known acts with a comma in their own name, add more as people report them.
const SEPARATOR = /,\s*(?!The Creator\b|Wind (?:&|and) Fire\b|Stills\b|Nash (?:&|and) Young\b)/i;

/** The artists in a "A, B" credit. */
export function splitArtistNames(credit: string): string[] {
  return credit.split(SEPARATOR).filter(Boolean);
}
