import type { MapRow } from './types';

const GAME = ['gm_construct', 'gm_flatgrass'];
const ADDONS: Record<string, string[]> = {
  'Addon: darkrp-city-pack': ['rp_bangclaw', 'rp_downtown_v4c_v2', 'rp_evocity_v33x'],
  'Addon: ttt-classics': ['ttt_67thway_v4', 'ttt_lost_temple_v2', 'ttt_minecraft_b5', 'ttt_rooftops_2016'],
};
const WORKSHOP: [string, string[]][] = [
  ['gm_bigcity', ['gm_bigcity']],
  ['gm_fork', ['gm_fork']],
  ['Freespace 13', ['gm_freespace_13']],
  ['Rockford (roleplay map)', ['rp_rockford_v2b']],
  ['TTT Community Pool', ['ttt_community_bowling_v5a', 'ttt_community_pool_revamped']],
  ['Zavod Yantar', ['gm_zavod_yantar']],
];
const COUNTER_STRIKE = [
  'cs_assault', 'cs_compound', 'cs_havana', 'cs_italy', 'cs_militia', 'cs_office', 'de_aztec', 'de_cbble', 'de_chateau',
  'de_dust', 'de_dust2', 'de_inferno', 'de_nuke', 'de_piranesi', 'de_port', 'de_prodigy', 'de_tides', 'de_train',
];
const HALF_LIFE = [
  'd1_trainstation_01', 'd1_trainstation_02', 'd1_trainstation_03', 'd1_canals_01', 'd1_canals_05', 'd1_eli_01',
  'd1_town_01', 'd1_town_02', 'd2_coast_01', 'd2_coast_03', 'd2_prison_01', 'd2_prison_04', 'd3_c17_01', 'd3_c17_05',
  'd3_c17_12', 'd3_citadel_01', 'd3_citadel_05', 'd3_breen_01',
];

const PREFIXES = ['gm', 'rp', 'ttt', 'zs', 'ph', 'mu', 'dr', 'jb'];
const PLACES = [
  'abandoned', 'academy', 'apartments', 'arctic', 'bunker', 'canyon', 'carrier', 'catacombs', 'cliffside', 'depot',
  'docks', 'embassy', 'factory', 'farmhouse', 'forest', 'harbor', 'highrise', 'hotel', 'island', 'lakeside', 'mansion',
  'metro', 'mineshaft', 'motel', 'observatory', 'outpost', 'quarry', 'refinery', 'sawmill', 'subway', 'valley', 'warehouse',
];
const ENDINGS = ['', '_v2', '_b3', '_final', '_night', '_v4a', '_2019'];

/** `total` maps, or the hand-written ones if that is more. */
export function mockMaps(total: number): MapRow[] {
  const maps: MapRow[] = [];
  const add = (name: string, group: string) => {
    const id = maps.length + 1;
    const nav = id % 5 === 1 ? 'has nav' : id % 11 === 6 ? 'has nav (in addon)' : '';
    maps.push({ id, name, group, nav, size: 9_000_000 + ((id * 7_919_317) % 130_000_000) });
  };

  for (const name of GAME) add(name, "Garry's Mod");
  for (const [group, names] of Object.entries(ADDONS)) for (const name of names) add(name, group);
  for (const [title, names] of WORKSHOP) for (const name of names) add(name, `Workshop: ${title}`);
  const others = COUNTER_STRIKE.length + HALF_LIFE.length;
  for (let i = 0; maps.length + others < total; i++) {
    const place = PLACES[(i * 5) % PLACES.length]!;
    const ending = ENDINGS[i % ENDINGS.length]!;
    // Past the first few hundred the names repeat, so they get a number.
    const number = i >= PLACES.length * ENDINGS.length ? `_${Math.floor(i / 224) + 1}` : '';
    const name = `${PREFIXES[i % PREFIXES.length]}_${place}${ending}${number}`;
    const title = place[0]!.toUpperCase() + place.slice(1);
    add(name, `Workshop: ${title} maps${number.replace('_', ' ')}`);
  }
  for (const name of COUNTER_STRIKE) add(name, 'Counter-Strike: Source');
  for (const name of HALF_LIFE) add(name, 'Half-Life 2');
  return maps;
}
