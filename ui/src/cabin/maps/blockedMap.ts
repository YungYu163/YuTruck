/**
 * What the Maps app says instead of the map when the player plays on a map YestPlay doesn't allow (the host
 * tells: a map by HVT, Heavy Vehicles Turkey), in the game's language: every language the game has, by
 * its own codes (`locale/<code>` in its archives). HVT and YestPlay are names, the same in every language.
 * The game shows Silesian players Polish (pl_si), and so does this.
 */
export const HVT_MAP_MESSAGES: Record<string, string> = {
  bg_bg: 'Картите от HVT не са разрешени в YestPlay. Свържете се с YestPlay, за да научите повече.',
  ca_es: "Els mapes d'HVT no estan permesos a YestPlay. Contacta amb YestPlay per saber-ne més.",
  cs_cz: 'Mapy od HVT nejsou ve YestPlay povoleny. Pro více informací kontaktujte YestPlay.',
  da_dk: 'Kort fra HVT er ikke tilladt i YestPlay. Kontakt YestPlay for at få mere at vide.',
  de_de: 'Karten von HVT sind in YestPlay nicht erlaubt. Kontaktiere YestPlay, um mehr zu erfahren.',
  el_gr: 'Οι χάρτες της HVT δεν επιτρέπονται στο YestPlay. Επικοινωνήστε με το YestPlay για να μάθετε περισσότερα.',
  en_gb: 'Maps by HVT are not allowed in YestPlay. Contact YestPlay to learn more.',
  en_us: 'Maps by HVT are not allowed in YestPlay. Contact YestPlay to learn more.',
  es_es: 'Los mapas de HVT no están permitidos en YestPlay. Contacta con YestPlay para saber más.',
  es_la: 'Los mapas de HVT no están permitidos en YestPlay. Comunícate con YestPlay para saber más.',
  et_ee: 'HVT kaardid ei ole YestPlays lubatud. Lisateabe saamiseks võta ühendust YestPlayga.',
  eu_es: 'HVTren mapak ez daude baimenduta YestPlayn. Jarri harremanetan YestPlayrekin gehiago jakiteko.',
  fi_fi: 'HVT:n kartat eivät ole sallittuja YestPlayssa. Ota yhteyttä YestPlayhin saadaksesi lisätietoja.',
  fr_ca: 'Les cartes de HVT ne sont pas permises dans YestPlay. Communiquez avec YestPlay pour en savoir plus.',
  fr_fr: 'Les cartes de HVT ne sont pas autorisées dans YestPlay. Contactez YestPlay pour en savoir plus.',
  gl_es: 'Os mapas de HVT non están permitidos en YestPlay. Contacta con YestPlay para saber máis.',
  hr_hr: 'Karte od HVT-a nisu dopuštene u YestPlayu. Za više informacija obratite se YestPlayu.',
  hu_hu: 'A HVT térképei nem engedélyezettek a YestPlayben. További információért lépj kapcsolatba a YestPlayjel.',
  it_it: 'Le mappe di HVT non sono consentite in YestPlay. Contatta YestPlay per saperne di più.',
  ja_jp: 'HVTのマップはYestPlayでは使用できません。詳しくはYestPlayにお問い合わせください。',
  ka_ge: 'HVT-ის რუკები YestPlay-ში დაშვებული არ არის. მეტის გასაგებად დაუკავშირდით YestPlay-ს.',
  ko_kr: 'HVT의 지도는 YestPlay에서 허용되지 않습니다. 자세한 내용은 YestPlay에 문의하세요.',
  lt_lt: 'HVT žemėlapiai YestPlay neleidžiami. Norėdami sužinoti daugiau, susisiekite su YestPlay.',
  lv_lv: 'HVT kartes YestPlay nav atļautas. Lai uzzinātu vairāk, sazinieties ar YestPlay.',
  mk_mk: 'Мапите од HVT не се дозволени во YestPlay. Контактирајте го YestPlay за да дознаете повеќе.',
  nl_nl: 'Kaarten van HVT zijn niet toegestaan in YestPlay. Neem contact op met YestPlay voor meer informatie.',
  no_no: 'Kart fra HVT er ikke tillatt i YestPlay. Kontakt YestPlay for å finne ut mer.',
  pl_pl: 'Mapy od HVT nie są dozwolone w YestPlay. Skontaktuj się z YestPlay, aby dowiedzieć się więcej.',
  pl_si: 'Mapy od HVT nie są dozwolone w YestPlay. Skontaktuj się z YestPlay, aby dowiedzieć się więcej.',
  pt_br: 'Mapas da HVT não são permitidos no YestPlay. Entre em contato com o YestPlay para saber mais.',
  pt_pt: 'Os mapas da HVT não são permitidos no YestPlay. Contacte o YestPlay para saber mais.',
  ro_ro: 'Hărțile HVT nu sunt permise în YestPlay. Contactează YestPlay pentru a afla mai multe.',
  ru_ru: 'Карты от HVT не разрешены в YestPlay. Свяжитесь с YestPlay, чтобы узнать больше.',
  sk_sk: 'Mapy od HVT nie sú vo YestPlay povolené. Pre viac informácií kontaktujte YestPlay.',
  sl_sl: 'Zemljevidi HVT v YestPlayu niso dovoljeni. Za več informacij se obrnite na YestPlay.',
  sr_sp: 'Mape od HVT-a nisu dozvoljene u YestPlay-u. Kontaktirajte YestPlay da saznate više.',
  sr_sr: 'Мапе од HVT-а нису дозвољене у YestPlay-у. Контактирајте YestPlay да сазнате више.',
  sv_se: 'Kartor från HVT är inte tillåtna i YestPlay. Kontakta YestPlay för att få veta mer.',
  tr_tr: "HVT haritalarına YestPlay'de izin verilmiyor. Daha fazla bilgi için YestPlay ile iletişime geçin.",
  uk_uk: "Карти від HVT не дозволені у YestPlay. Зв'яжіться з YestPlay, щоб дізнатися більше.",
  vi_vn: 'Bản đồ của HVT không được phép sử dụng trong YestPlay. Liên hệ YestPlay để tìm hiểu thêm.',
  zh_cn: 'YestPlay 不允许使用 HVT 的地图。如需了解详情，请联系 YestPlay。',
  zh_tw: 'YestPlay 不允許使用 HVT 的地圖。如需瞭解詳情，請聯絡 YestPlay。',
}

/** The message in the game's `language`, or English for one not listed (a mod's). */
export function hvtMapMessage(language: string | null): string {
  return HVT_MAP_MESSAGES[language ?? ''] ?? HVT_MAP_MESSAGES.en_us
}
