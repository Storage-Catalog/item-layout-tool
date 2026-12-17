// The data version of each Minecraft release the planner has a catalog for (`public/items/versions.json`). A
// schematic export converts its content to one of these. `npm run fetch:items` warns when it fetches a release that
// is missing here or whose client jar disagrees (`version.json`'s `world_version`).
export const MINECRAFT_DATA_VERSIONS: Readonly<Record<string, number>> = Object.freeze({
  "26.4.1": 5141,
  "26.4": 5136,
  "26.3": 5023,
  "26.2": 4903,
  "26.1.2": 4790,
  "26.1.1": 4788,
  "26.1": 4786,
  "1.21.11": 4671,
  "1.21.10": 4556,
  "1.21.9": 4554,
  "1.21.8": 4440,
  "1.21.7": 4438,
  "1.21.6": 4435,
  "1.21.5": 4325,
  "1.21.4": 4189,
  "1.21.3": 4082,
  "1.21.1": 3955,
  "1.20.6": 3839,
  "1.20.4": 3700,
  "1.20.1": 3465,
  "1.19.4": 3337,
  "1.19.2": 3120,
  "1.18.2": 2975,
  "1.17.1": 2730,
  "1.16.5": 2586,
  "1.15.2": 2230,
  "1.14.4": 1976,
  "1.13.2": 1631,
  "1.12.2": 1343,
});

export function dataVersionForGameVersion(gameVersion: string): number | null {
  return Object.hasOwn(MINECRAFT_DATA_VERSIONS, gameVersion) ? MINECRAFT_DATA_VERSIONS[gameVersion] : null;
}
