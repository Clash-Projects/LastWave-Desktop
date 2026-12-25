// shortcut: only well-known acts with a comma in their own name, add more as people report them.
const SEPARATOR = /,(?!\s*(?:The Creator|Wind (?:&|and) Fire|Stills|Nash (?:&|and) Young)\b)\s*/i;

/** The artists in a "A, B" credit. */
export function splitArtistNames(credit: string): string[] {
  return credit.split(SEPARATOR).filter(Boolean);
}
