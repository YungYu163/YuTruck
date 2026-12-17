/**
 * YestPlay's own identity for this fork. Internal package, plugin and data-folder names deliberately remain
 * compatible with the GPL WestPlay 2.4.1 base so existing installations keep their settings, maps and plugin;
 * everything the player is asked to recognise as the product says YestPlay instead.
 */
export const BRAND = {
  name: 'YestPlay',
  byline: 'by YUX2004',
  version: '2.4.1-yux2004.1',
  base: 'WestPlay 2.4.1',
  logo: '/yestplay.svg',
} as const
