# YestPlay by YUX2004 — companion rebrand

Version: `2.4.1-yux2004.1`

YestPlay is an unofficial GPL fork of WestPlay 2.4.1. It is not affiliated with or endorsed by the original
WestPlay author. The original copyright notices, `LICENSE`, and third-party notices are retained unchanged.
No closed-source WestPlay interface or assets were copied; the new identity below is original to this fork.

## Identity

- Product, window, companion header, onboarding copy and companion pages now say **YestPlay by YUX2004**.
- Original logo: `ui/public/yestplay.svg` — a white Y/road junction and snowflake on a petrol-to-ice-cyan
  ground, with an amber signal accent.
- Companion visual language redesigned around cold-chain colours: deep petrol, ice cyan and amber; angular
  clipped corners; a framed sidebar; an amber selected-section marker; and a fork-attribution card replacing
  the upstream social links.
- Tagline: “Another road for the cab screen” / 「中控螢幕的另一條道路」.

## Reefer-first home page

- The Truck Screen page now opens with a YestPlay hero card presenting **Native reefer control** /
  「冷藏原生入中控」: temperature, setpoint, power, mode, defrost and pre-cool from Home, with no Safari
  workaround.
- The Reefer cabin app itself was not modified.

## Attribution and support

- Sidebar footer and About page state the edition, full fork version, unofficial-fork status, WestPlay 2.4.1
  base, retained original copyright/licence, and GPL-3.0-or-later.
- The support section is renamed “Original author” / 「原作者」 in English and Chinese and explicitly says its
  Kreosus button supports the original WestPlay author, not YUX2004.
- README title, logo, version badge and licence section carry the same attribution. The upstream download
  badge was removed so it cannot be mistaken for a YestPlay download.

## Update safety

- The upstream updater is disabled in both the companion UI and the Tauri backend, and its endpoint was removed
  from `app/tauri.conf.json`. An official WestPlay build can therefore no longer replace YestPlay and erase the
  native Reefer edition. Fork updates must be installed from YestPlay releases.

## Compatibility deliberately retained

- Internal crate/package/plugin names, the Tauri identifier, settings/map data folders and log paths remain
  WestPlay-compatible. This preserves existing settings, prepared maps, sign-ins and the installed game plugin
  instead of forcing a migration for a visual rebrand.
- Other locales received the YestPlay name and English brand copy; English, Traditional Chinese and Simplified
  Chinese brand/support copy are fully localized. Translating the new brand lines in the remaining locales is
  still recommended before a public release.

## Verification

- `npx tsc -b` — passed.
- `npm test` — 74 test files, 523 tests passed.
- `npm run lint` — 0 errors, 18 pre-existing warnings.
- `LICENSE` — unchanged.
- Rust/Tauri and in-game behaviour were not compiled or tested in this Linux environment; verify on Windows with
  the established sequence: build `westplay-plugin`, run the companion, reinstall from Setup, then confirm the
  Reefer app temperature and controls in the cab.
