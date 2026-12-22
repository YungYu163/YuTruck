//! 駕駛室喇叭配置：每部車的喇叭在駕駛室內的位置，以及各自負責的頻段，
//! 令影片聲音如同由車內喇叭發出，環繞駕駛者頭部播放。
//!
//! 遊戲本身並不記錄喇叭位置，車輛定義與內飾模型均無標記，因此各車型的
//! 喇叭均在此按實測逐一放置。座標採用 SDK 的駕駛室空間：以駕駛室轉動
//! 支點為原點，單位為米，橫軸向右、縱軸向上、深度軸向後，駕駛室中線
//! 為橫軸零點。內飾模型在其車身模型內有專屬定位點，而 SDK 空間始於
//! 車身模型的駕駛室定位點，故內飾模型上的一點換算至駕駛室空間時，
//! 需加上兩定位點之差。
//!
//! 每隻喇叭只播放指定頻段，方式如同汽車音響分音：同一側的不同頻率
//! 由同一位置發出；電平則按其位置逐隻調校，如同汽車音響調音師的做法。

use serde::{Deserialize, Serialize};

/// 喇叭播放的聲道。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Channel {
    Left,
    Right,
    /// 左右混合播放（低音單元或中置補聲）。
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Speaker {
    /// 播放頻段：由下限至上限，單位為赫茲；零表示該方向不設限。
    pub band: [f32; 2],
    /// 相對於其他喇叭的音量，單位為分貝。
    pub level: f32,
    pub channel: Channel,
    /// 在駕駛室內的位置（駕駛室空間，單位為米）。
    pub at: [f32; 3],
    /// 較其餘喇叭延遲播放的時間，單位為毫秒：後置補聲靠此延遲，
    /// 令耳朵以先聽到的前方喇叭判斷音樂方位（見 [`assemble`]）。
    #[serde(default)]
    pub delay: f32,
}

/// 頻段該方向不設限。
const NO_LIMIT: f32 = 0.0;

/// 建立一隻預設無延遲的喇叭；常數函數以便靜態表在編譯期組成。
const fn make_speaker(band: [f32; 2], level: f32, channel: Channel, at: [f32; 3]) -> Speaker {
    Speaker { band, level, channel, at, delay: 0.0 }
}

// 貨車喇叭表：位置均按內飾模型實測後換算至駕駛室空間，各表左右對稱，
// 故右軚版本沿用同一組位置；頻段劃分令同一側的聲音來自同一處。

/// Scania S：兩側車門低位各一隻低音、兩側 A 柱各一隻高音，車頂飾板
/// 中部擋風玻璃後方有低音單元，飾板接縫兩側各一隻。車門負責主體與
/// 人聲，A 柱負責高頻且分頻偏低，令更多人聲來自上方而非膝部；車頂
/// 負責車門以下的低頻，左右混合，兩隻各降低電平，合計約等於一隻
/// 喇叭的份量，避免共享低頻過量。位置按內飾模型牆壁、地板與擋風
/// 玻璃量度，車頂單元則取模型本身的格柵位置。
const SCANIA_S_SET: &[Speaker] = &[
    make_speaker([80.0, 2000.0], 0.0, Channel::Left, [-1.065, 0.69, -0.216]),
    make_speaker([80.0, 2000.0], 0.0, Channel::Right, [1.065, 0.69, -0.216]),
    make_speaker([2000.0, NO_LIMIT], 0.0, Channel::Left, [-1.015, 1.46, -0.586]),
    make_speaker([2000.0, NO_LIMIT], 0.0, Channel::Right, [1.015, 1.46, -0.586]),
    make_speaker([NO_LIMIT, 80.0], -6.0, Channel::Both, [-0.185, 2.41, 0.084]),
    make_speaker([NO_LIMIT, 80.0], -6.0, Channel::Both, [0.185, 2.41, 0.084]),
];

/// Scania R：與 S 共用同一批內飾模型，喇叭單元相同，只是 R 的駕駛室
/// 放置內飾的位置較低且略為靠前，故整組位置相應下移並微調深度。
const SCANIA_R_SET: &[Speaker] = &[
    make_speaker([80.0, 2000.0], 0.0, Channel::Left, [-1.065, 0.534, -0.217]),
    make_speaker([80.0, 2000.0], 0.0, Channel::Right, [1.065, 0.534, -0.217]),
    make_speaker([2000.0, NO_LIMIT], 0.0, Channel::Left, [-1.015, 1.304, -0.587]),
    make_speaker([2000.0, NO_LIMIT], 0.0, Channel::Right, [1.015, 1.304, -0.587]),
    make_speaker([NO_LIMIT, 80.0], -6.0, Channel::Both, [-0.185, 2.254, 0.083]),
    make_speaker([NO_LIMIT, 80.0], -6.0, Channel::Both, [0.185, 2.254, 0.083]),
];

/// DAF XF、XG 與 XG+：兩側車門前部低位各一隻低音、儀表板上方 A 柱
/// 各一隻高音、車頂飾板前端兩端與 A 柱交界處各一隻，飾板中部另有
/// 一隻。各內飾模型前部相同，只有車頂與後部不同，故共用一組。
/// 三路前方聲場加中置：車門只負責中低頻，避免人聲來自膝部；兩端
/// 高而靠前的位置負責中頻與人聲，處於視線高度；A 柱負責高頻，
/// 緊貼兩端單元；中部為左右混合的中置補聲，處於人聲頻段且電平
/// 較低，穩住聲像中央（駕駛者坐在左側）。頻段若重疊，同一聲音會
/// 由多處發出而模糊，低頻亦會過量，故各頻段互不重疊。
const DAF_2021_SET: &[Speaker] = &[
    make_speaker([60.0, 400.0], 0.0, Channel::Left, [-1.128, 0.896, 0.066]),
    make_speaker([60.0, 400.0], 0.0, Channel::Right, [1.128, 0.896, 0.066]),
    make_speaker([4000.0, NO_LIMIT], 0.0, Channel::Left, [-1.078, 1.596, -0.434]),
    make_speaker([4000.0, NO_LIMIT], 0.0, Channel::Right, [1.078, 1.596, -0.434]),
    make_speaker([400.0, 4000.0], 0.0, Channel::Left, [-0.828, 2.026, -0.164]),
    make_speaker([400.0, 4000.0], 0.0, Channel::Right, [0.828, 2.026, -0.164]),
    make_speaker([250.0, 4000.0], -6.0, Channel::Both, [0.0, 1.996, -0.194]),
];

/// DAF XD（日間、臥舖與高頂臥舖駕駛室）：沿用 XF 與 XG 的單元但位置
/// 較低。其內飾模型由車頂以下與上述車型相同，車門、A 柱、擋風玻璃
/// 及兩端單元所在的頭頂控制台前部均一致，只是車頂較低；駕駛室放置
/// 內飾的位置亦較低且較靠前，故整組位置相應下移並前移。
const DAF_XD_SET: &[Speaker] = &[
    make_speaker([60.0, 400.0], 0.0, Channel::Left, [-1.128, 0.127, -0.159]),
    make_speaker([60.0, 400.0], 0.0, Channel::Right, [1.128, 0.127, -0.159]),
    make_speaker([4000.0, NO_LIMIT], 0.0, Channel::Left, [-1.078, 0.827, -0.659]),
    make_speaker([4000.0, NO_LIMIT], 0.0, Channel::Right, [1.078, 0.827, -0.659]),
    make_speaker([400.0, 4000.0], 0.0, Channel::Left, [-0.828, 1.257, -0.389]),
    make_speaker([400.0, 4000.0], 0.0, Channel::Right, [0.828, 1.257, -0.389]),
    make_speaker([250.0, 4000.0], -6.0, Channel::Both, [0.0, 1.227, -0.419]),
];

/// Iveco S-Way（Active Space 駕駛室，各款內飾）：每側車門前部低位
/// 條紋面板後有兩隻單元，大低音在下、高音在其上方偏後，別無其他
/// 喇叭（儀表板頂部的槽是擋風玻璃加熱器）。低音取面板前部中央，
/// 高音取面板上緣開始收窄處。每側兩路分音：低音負責分頻點以下
/// 全部聲音（無獨立低音單元），高音負責其上高頻。
const IVECO_SWAY_SET: &[Speaker] = &[
    make_speaker([NO_LIMIT, 2000.0], 0.0, Channel::Left, [-1.062, 0.834, 0.199]),
    make_speaker([NO_LIMIT, 2000.0], 0.0, Channel::Right, [1.062, 0.834, 0.199]),
    make_speaker([2000.0, NO_LIMIT], 0.0, Channel::Left, [-1.062, 0.954, 0.399]),
    make_speaker([2000.0, NO_LIMIT], 0.0, Channel::Right, [1.062, 0.954, 0.399]),
];

/// Volvo FH（各款內飾）：每側車門前部低位一隻低音，床位上方後牆
/// 兩側各一塊面板；無高音、無中置，座椅旁的牌、攝像頭外殼及其
/// 上方飾件、駕駛者車門上方的電話喇叭均不是音響喇叭。車門與後牆
/// 單元均為內飾模型本身的格柵，各款內飾一致，超長駕駛室的後牆
/// 較靠後。車門負責前方聲場，分頻點以上全部聲音包括人聲與高頻
/// 均由此發出；後牆一對只負責其下低頻，該頻段聽不出方向，不會
/// 把音樂拉到駕駛者頭後。曾試全頻播放及後牆負責至中頻，均令
/// 低中頻重疊混濁、人聲與高頻被掩蓋，故採現行劃分。
const VOLVO_FH_SET: &[Speaker] = &[
    make_speaker([80.0, NO_LIMIT], 0.0, Channel::Left, [-1.045, 0.436, -0.524]),
    make_speaker([80.0, NO_LIMIT], 0.0, Channel::Right, [1.045, 0.436, -0.524]),
    make_speaker([NO_LIMIT, 80.0], 0.0, Channel::Left, [-0.802, 1.372, 1.286]),
    make_speaker([NO_LIMIT, 80.0], 0.0, Channel::Right, [0.802, 1.372, 1.286]),
];

/// MAN TGX（各款駕駛室與內飾）：每側三隻，均為織物格柵後的圓形
/// 單元，車門前部低位一隻低音、車門高位一隻較小單元、A 柱盲點
/// 感應燈上方一隻高音。車門格柵為內飾紋理上的透氣織物，可見其後
/// 單元圓盤，位置按圓盤中心經格柵紋理座標換算；高音格柵位於
/// 後視鏡內飾部件上。各駕駛室只差車頂，放置方式一致。三路前方
/// 聲場如同 DAF：低音負責低頻與低中頻，車門高位單元負責人聲與
/// 大部分音樂，A 柱負責高頻。
const MAN_TGX_2020_SET: &[Speaker] = &[
    make_speaker([NO_LIMIT, 400.0], 0.0, Channel::Left, [-1.016, 0.039, -0.200]),
    make_speaker([NO_LIMIT, 400.0], 0.0, Channel::Right, [1.016, 0.039, -0.200]),
    make_speaker([400.0, 4000.0], 0.0, Channel::Left, [-1.042, 0.413, -0.139]),
    make_speaker([400.0, 4000.0], 0.0, Channel::Right, [1.042, 0.413, -0.139]),
    make_speaker([4000.0, NO_LIMIT], 0.0, Channel::Left, [-1.058, 1.181, -0.402]),
    make_speaker([4000.0, NO_LIMIT], 0.0, Channel::Right, [1.058, 1.181, -0.402]),
];

/// Volvo FH16 舊款（各駕駛室、兩款內飾模型）：每側車門座椅旁一隻
/// 單元，別無其他，位於車門圓形格柵之後。每隻播放其一側的全部
/// 聲音，不分頻。
const VOLVO_FH16_2009_SET: &[Speaker] = &[
    make_speaker([NO_LIMIT, NO_LIMIT], 0.0, Channel::Left, [-1.120, 0.612, 0.280]),
    make_speaker([NO_LIMIT, NO_LIMIT], 0.0, Channel::Right, [1.120, 0.612, 0.280]),
];

/// Renault Magnum（各款內飾，同一模型）：主單元在兩側車窗上方的
/// 車頂角落，高音在頭頂控制台前部下方、後視鏡兩側。車頂格柵在
/// 儀表板紋理上繪有單元，位置按其中心經格柵紋理座標換算；高音
/// 為向下發聲的小圓盤。每側兩路分音：車頂單元負責分頻點以下，
/// 高音負責其上。
const RENAULT_MAGNUM_SET: &[Speaker] = &[
    make_speaker([NO_LIMIT, 2000.0], 0.0, Channel::Left, [-1.052, 2.192, 0.173]),
    make_speaker([NO_LIMIT, 2000.0], 0.0, Channel::Right, [1.052, 2.192, 0.173]),
    make_speaker([2000.0, NO_LIMIT], 0.0, Channel::Left, [-0.429, 1.656, -0.312]),
    make_speaker([2000.0, NO_LIMIT], 0.0, Channel::Right, [0.429, 1.656, -0.312]),
];

/// Iveco Hi-Way（單一駕駛室與內飾模型，佈局與 Stralis 相同而頂部
/// 單元較大）：頭頂控制台兩端後各一隻，兩側牆壁高處燈旁各一隻。
/// 控制台單元格柵在儀表板圖標紋理上，牆壁單元為燈後橢圓蜂窩
/// 格柵；各對均按駕駛室中線對稱放置。分頻如同 Stralis：控制台
/// 單元負責分頻點以下，頂部單元負責其上。
const IVECO_HIWAY_SET: &[Speaker] = &[
    make_speaker([NO_LIMIT, 4000.0], 0.0, Channel::Left, [-1.020, 1.739, 0.005]),
    make_speaker([NO_LIMIT, 4000.0], 0.0, Channel::Right, [1.020, 1.739, 0.005]),
    make_speaker([4000.0, NO_LIMIT], 0.0, Channel::Left, [-0.983, 2.300, 0.539]),
    make_speaker([4000.0, NO_LIMIT], 0.0, Channel::Right, [0.983, 2.300, 0.539]),
];

/// Scania R 舊款與 Streamline（各駕駛室，同一內飾模型，每側兩隻）：
/// 車門座椅旁一隻低音，位於網格格柵之後；A 柱後視鏡高度一隻
/// 高音，為儀表板紋理上的圓形網格。高頂駕駛室頭後圓形深色圓盤
/// 無格柵，屬燈具而非喇叭。各對按駕駛室中線對稱放置。每側兩路
/// 分音如同 S 的車門與 A 柱：車門負責分頻點以下全部聲音（無獨立
/// 低音單元），A 柱負責高頻。
const SCANIA_R_2009_SET: &[Speaker] = &[
    make_speaker([NO_LIMIT, 2000.0], 0.0, Channel::Left, [-1.044, 0.569, 0.312]),
    make_speaker([NO_LIMIT, 2000.0], 0.0, Channel::Right, [1.044, 0.569, 0.312]),
    make_speaker([2000.0, NO_LIMIT], 0.0, Channel::Left, [-1.053, 1.070, -0.467]),
    make_speaker([2000.0, NO_LIMIT], 0.0, Channel::Right, [1.053, 1.070, -0.467]),
];

/// Mercedes-Benz Actros（各款駕駛室與內飾，兩種飾面相同）：每側
/// 三隻，車門前部低位一隻低音、A 柱一隻高音、車門上方頭頂儲物
/// 架側面一隻圓形單元，均為內飾模型本身的格柵。車門格柵為貼花，
/// 其上繪有單元，位置按中心經格柵紋理座標換算；A 柱為細節紋理
/// 上的網格圓盤；頭頂一對為蜂窩格柵，模型中駕駛者一側較靠後，
/// 故左右深度不同。三路前方聲場如同 DAF：低音負責低頻，頭頂一對
/// 在頭旁高處負責人聲，A 柱負責高頻。
const ACTROS_2014_SET: &[Speaker] = &[
    make_speaker([NO_LIMIT, 400.0], 0.0, Channel::Left, [-1.083, 0.944, -0.058]),
    make_speaker([NO_LIMIT, 400.0], 0.0, Channel::Right, [1.083, 0.944, -0.058]),
    make_speaker([400.0, 4000.0], 0.0, Channel::Left, [-1.058, 2.123, 0.420]),
    make_speaker([400.0, 4000.0], 0.0, Channel::Right, [1.055, 2.123, 0.273]),
    make_speaker([4000.0, NO_LIMIT], 0.0, Channel::Left, [-1.068, 1.508, -0.237]),
    make_speaker([4000.0, NO_LIMIT], 0.0, Channel::Right, [1.068, 1.508, -0.237]),
];

/// 按 SDK 車型識別碼查貨車喇叭表，識別碼可帶或不帶車輛前綴；
/// 未知車型回傳空值，其聲音原樣播放。共用駕駛室或內飾的車型
/// 在對照表中指向同一組：電動 S 沿用 S 的駕駛室與內飾（只差儀表板
/// 與座椅，車門、A 柱、車頂格柵相同，轉動支點亦同）；FH16 中期款
/// 的車門與後牆與新款 FH 相同，放置方式亦同；模組版 DAF XG+ 保留
/// 原駕駛室，頭部位置略低而座椅相同；XF Electric 沿用 XF 的駕駛室
/// 與內飾，車門、A 柱、頭頂控制台均相同，放置方式亦同。
pub fn in_truck(id: &str) -> Option<&'static [Speaker]> {
    let model = id.strip_prefix("vehicle.").unwrap_or(id);
    const TRUCK_LOOKUP: &[(&str, &'static [Speaker])] = &[
        ("scania.s_2016", SCANIA_S_SET),
        ("scania.s_2024e", SCANIA_S_SET),
        ("scania.r_2016", SCANIA_R_SET),
        ("iveco.sway", IVECO_SWAY_SET),
        ("iveco.hiway", IVECO_HIWAY_SET),
        ("man.tgx_2020", MAN_TGX_2020_SET),
        ("mercedes.actros2014", ACTROS_2014_SET),
        ("scania.r", SCANIA_R_2009_SET),
        ("scania.streamline", SCANIA_R_2009_SET),
        ("renault.magnum", RENAULT_MAGNUM_SET),
        ("volvo.fh_2021", VOLVO_FH_SET),
        ("volvo.fh_2024", VOLVO_FH_SET),
        ("volvo.fh16_2012", VOLVO_FH_SET),
        ("volvo.fh16", VOLVO_FH16_2009_SET),
        ("daf.2021", DAF_2021_SET),
        ("new_daf.2021", DAF_2021_SET),
        ("daf.xf_electric", DAF_2021_SET),
        ("daf.xd", DAF_XD_SET),
    ];
    for &(model_id, set) in TRUCK_LOOKUP {
        if model_id == model {
            return Some(set);
        }
    }
    None
}

/// 客車車身的喇叭配置（客車擴充內容；真車有駕駛艙系統與乘客系統
/// 兩套），位置以其內飾模型自身空間記錄：以駕駛者頭部為原點（模型
/// 原點，如各貨車實測所得；MAN Lion's Coach 的軚盤橫軸為零），單位
/// 為米，橫軸向右、縱軸向上、深度軸向後。分兩組，由 companion 設定
/// 選擇播放哪一組（見 [`crate::settings::CoachSpeakers`]）：駕駛者組
/// 環繞駕駛座，乘客組為沿通道排列的全部頭頂單元。位置按內飾模型
/// 格柵紋理尋得，駕駛者組經車主在遊戲內確認。
///
/// 車身以正在駕駛的車輛為準，遊戲在玩家上車一刻即告知，永不取自
/// 存檔（存檔寫入後購買或取用的客車不在其中）：取其車型與軸數。
/// 每款客車底盤只配一款車身，內飾亦然：兩軸為短車身，三軸為長
/// 車身。
pub struct Coach {
    /// 車型，即 SDK 名稱去掉車輛前綴後的寫法。
    pub model: &'static str,
    /// 該車身唯一底盤的軸數。
    pub axles: u32,
    /// 車身內飾的定義名稱，用於記錄。
    pub interior: &'static str,
    /// 駕駛者喇叭的位置。
    pub driver: &'static [[f32; 3]],
    /// 頭頂單元的排：每排的橫軸位置、高度，以及各單元沿車身的深度。
    pub rows: &'static [Row],
}

/// 一排客車頭頂單元：格柵中心位於單元中心線上，高度為格柵面高度，
/// 每個深度對應一隻單元的格柵中心（按其面板紋理映射量度）。
pub struct Row {
    pub x: f32,
    pub y: f32,
    pub z: &'static [f32],
}

/// MAN Lion's Coach 的駕駛者喇叭（兩款車身相同）：駕駛者雙腿旁低位
/// 各一隻圓形單元，為細節紋理上的大型圓形格柵，左側在側面板上，
/// 右側在軚柱右方控制台側面。
const MAN_LIONS_DRIVER_UNITS: &[[f32; 3]] = &[[-0.388, -0.983, -0.738], [0.305, -0.832, -0.845]];
/// MAN 的頭頂單元排：每隻單元後端有半橢圓形透氣格柵，後部單元的
/// 平面板映射同一紋理部分；右排被中門打斷，故有缺口。短車身一排
/// 如下，長車身再往後延伸。
const MAN_LIONS_SHORT_ROWS: &[Row] = &[
    Row {
        x: -0.195,
        y: 0.951,
        z: &[0.989, 1.754, 2.530, 3.295, 4.060, 4.825, 5.590, 6.355, 7.119, 7.884, 8.649, 9.414, 9.979],
    },
    Row { x: 1.564, y: 0.952, z: &[0.889, 1.639, 2.400, 3.150, 3.900, 6.355, 7.119, 7.884, 8.649, 9.414, 9.979] },
];
const MAN_LIONS_LONG_ROWS: &[Row] = &[
    Row {
        x: -0.195,
        y: 0.951,
        z: &[
            0.989, 1.754, 2.530, 3.295, 4.060, 4.825, 5.590, 6.355, 7.119, 7.884, 8.649, 9.414, 10.179, 10.944, 11.780,
        ],
    },
    Row {
        x: 1.564,
        y: 0.952,
        z: &[0.889, 1.639, 2.400, 3.150, 3.900, 4.826, 7.119, 7.884, 8.649, 9.414, 10.179, 10.944, 11.780],
    },
];
/// Scania Touring 的駕駛者喇叭（兩款車身相同）：細節紋理上帶四顆
/// 螺絲的圓形格柵，一隻在駕駛者左腿旁，另一隻在儀表板右端入口
/// 梯級旁，向後發聲。車門與駕駛座上方的行李艙蓋是平坦面板，
/// 不是喇叭。
const SCANIA_TOURING_DRIVER_UNITS: &[[f32; 3]] = &[[-0.355, -0.874, -0.822], [1.708, -0.739, -0.943]];
/// Scania Touring 的頭頂單元排：每隻單元中心線上有圓形格柵。
/// 短車身如下，長車身再往後延伸一隻。
const SCANIA_TOURING_SHORT_ROWS: &[Row] = &[
    Row {
        x: -0.144,
        y: 0.972,
        z: &[0.821, 1.579, 2.337, 3.096, 3.854, 4.612, 5.371, 6.129, 6.887, 7.646, 8.404, 9.162, 9.917, 10.682],
    },
    Row {
        x: 1.434,
        y: 0.972,
        z: &[0.549, 1.298, 2.048, 2.797, 3.547, 6.193, 6.942, 7.692, 8.441, 9.191, 9.917, 10.682],
    },
];
const SCANIA_TOURING_LONG_ROWS: &[Row] = &[
    Row {
        x: -0.144,
        y: 0.972,
        z: &[0.821, 1.579, 2.337, 3.096, 3.854, 4.612, 5.371, 6.129, 6.887, 7.646, 8.404, 9.162, 9.917, 10.682, 11.447],
    },
    Row {
        x: 1.434,
        y: 0.972,
        z: &[0.549, 1.298, 2.048, 2.797, 3.547, 6.193, 6.942, 7.692, 8.441, 9.191, 9.917, 10.682, 11.447],
    },
];
/// Volvo 9700 的駕駛者喇叭：駕駛者頭後隔板上、頭枕兩側各一隻，
/// 為織物罩面，對應真車駕駛艙分區（音響主機上的駕駛艙旋鈕）。
const VOLVO_9700_DRIVER_UNITS: &[[f32; 3]] = &[[-0.411, 0.129, 0.365], [0.105, 0.129, 0.365]];
/// Volvo 9700 的頭頂單元：只有前方單元有建模，車廂其餘部分是低
/// 細節模型加一張烘焙紋理；格柵為每隻單元前部附近的透氣孔。
const VOLVO_9700_ROWS: &[Row] =
    &[Row { x: -0.331, y: 0.082, z: &[4.878, 5.716] }, Row { x: 1.705, y: 0.082, z: &[3.130, 4.031, 4.932] }];

/// 客車車身表：每款車型按其底盤軸數區分短、長車身。
const COACH_BODIES: &[Coach] = &[
    Coach {
        model: "man.lions_24",
        axles: 2,
        interior: "standard_121h4",
        driver: MAN_LIONS_DRIVER_UNITS,
        rows: MAN_LIONS_SHORT_ROWS,
    },
    Coach {
        model: "man.lions_24",
        axles: 3,
        interior: "standard_139h6",
        driver: MAN_LIONS_DRIVER_UNITS,
        rows: MAN_LIONS_LONG_ROWS,
    },
    Coach {
        model: "scania.touring_23",
        axles: 2,
        interior: "standard_129h4",
        driver: SCANIA_TOURING_DRIVER_UNITS,
        rows: SCANIA_TOURING_SHORT_ROWS,
    },
    Coach {
        model: "scania.touring_23",
        axles: 3,
        interior: "standard_137h6",
        driver: SCANIA_TOURING_DRIVER_UNITS,
        rows: SCANIA_TOURING_LONG_ROWS,
    },
    Coach {
        model: "volvo.9700_23",
        axles: 3,
        interior: "standard_143d6",
        driver: VOLVO_9700_DRIVER_UNITS,
        rows: VOLVO_9700_ROWS,
    },
];

/// 按車輛識別碼（SDK 寫法，可帶或不帶車輛前綴）與軸數查客車車身，
/// 不是客車或軸數不符時回傳空值。
pub fn coach(id: &str, axles: u32) -> Option<&'static Coach> {
    let model = id.strip_prefix("vehicle.").unwrap_or(id);
    for body in COACH_BODIES {
        if body.model == model && body.axles == axles {
            return Some(body);
        }
    }
    None
}

/// 該車輛識別碼是否屬於任何一款客車（不分車身）。
pub fn is_coach(id: &str) -> bool {
    let model = id.strip_prefix("vehicle.").unwrap_or(id);
    for body in COACH_BODIES {
        if body.model == model {
            return true;
        }
    }
    false
}

/// 聲速，單位為米每秒：客車遠處單元的聲音較遲到達。
const SPEED_OF_SOUND: f32 = 343.0;
/// 乘客頭頂單元的頻段，單位為赫茲：小型天花單元，深低頻不多。
const OVERHEAD_BAND: [f32; 2] = [100.0, 16_000.0];

impl Coach {
    /// 把駕駛者喇叭放到頭部位置周圍：頭部取 SDK 預設位置，即內飾
    /// 模型原點換算至駕駛室空間之處。每隻播放其一側的全部聲音，
    /// 如同客車駕駛艙單元，並按座位調校：較近的延遲較多且電平較低，
    /// 令各單元的聲音同時到達頭部且音量一致（Scania 入口處的單元
    /// 距離明顯較遠，左側一隻較近）。
    pub fn driver_speakers(&self, head: [f32; 3]) -> Vec<Speaker> {
        let farthest = self.driver.iter().map(|at| range_from_origin(*at)).fold(0.0, f32::max);
        let mut placed = Vec::new();
        for &at in self.driver {
            let near = range_from_origin(at);
            let delay = (farthest - near) / SPEED_OF_SOUND * 1000.0;
            let mut unit = make_speaker(
                [NO_LIMIT, NO_LIMIT],
                20.0 * (near / farthest).log10(),
                channel_for_x(at),
                offset_point(head, at),
            );
            unit.delay = delay;
            placed.push(unit);
        }
        placed
    }

    /// 把乘客頭頂單元放到頭部位置周圍：每隻按其所在排的一側播放，
    /// 頻段取頭頂單元頻段。不按駕駛座調校——客車車廂系統是乘客的，
    /// 駕駛者只是坐在座位上聽見：越靠後的單元按聲速自然越遲到達，
    /// 電平不另作補償。
    pub fn passenger_speakers(&self, head: [f32; 3]) -> Vec<Speaker> {
        let mut units: Vec<[f32; 3]> = Vec::new();
        for row in self.rows {
            for &z in row.z {
                units.push([row.x, row.y, z]);
            }
        }
        let nearest = units.iter().map(|at| range_from_origin(*at)).fold(f32::MAX, f32::min);
        let mut placed = Vec::new();
        for &at in &units {
            let delay = (range_from_origin(at) - nearest) / SPEED_OF_SOUND * 1000.0;
            let mut unit = make_speaker(OVERHEAD_BAND, 0.0, channel_for_x(at), offset_point(head, at));
            unit.delay = delay;
            placed.push(unit);
        }
        placed
    }
}

/// 內飾模型上一點與駕駛者頭部（模型原點）的距離，單位為米。
fn range_from_origin([x, y, z]: [f32; 3]) -> f32 {
    (x * x + y * y + z * z).sqrt()
}

/// 客車喇叭的聲道：在駕駛者頭部（模型橫軸零點）左邊為左聲道，
/// 否則為右聲道。
fn channel_for_x(at: [f32; 3]) -> Channel {
    if at[0] < 0.0 { Channel::Left } else { Channel::Right }
}

/// 兩點座標逐軸相加。
fn offset_point(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// 零件喇叭所在位置決定其分工（見 [`assemble`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// 門下：聲音主體；後方無低音時兼負低頻。
    Door,
    /// A 柱：高頻。
    Pillar,
    /// 風擋上方高處前方一對：人聲，位於眼前高度。
    Overhead,
    /// 中央：兩聲道混合，較輕，穩住聲場中央。
    Centre,
    /// 頭後後牆：最大單元作低音，較小者作輕量後方補聲（見 [`assemble`]）。
    Rear,
}

/// 貨車零件內一隻喇叭，座標在零件模型自身空間（米，x 向右、y 向上、z 向後）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unit {
    pub role: Role,
    pub at: [f32; 3],
    /// 環徑寬度（厘米）；只在決定分工時有意義（後牆單元），其餘由角色決定時為零。
    pub size: f32,
}

// 一般單元：尺寸不參與分工。
const fn plain_unit(role: Role, at: [f32; 3]) -> Unit {
    Unit { role, at, size: 0.0 }
}

// 後牆單元：size 為環徑厘米。
const fn rear_unit(size: f32, at: [f32; 3]) -> Unit {
    Unit { role: Role::Rear, at, size }
}

/// 某批零件的喇叭：模型檔名模式與其內喇叭；模式以星號結尾，代表所有同前綴模型。
struct PartSpeakerSet {
    model_patterns: &'static [&'static str],
    fitted_units: &'static [Unit],
}

// 組裝一組零件喇叭表項。
const fn part_set(
    model_patterns: &'static [&'static str],
    fitted_units: &'static [Unit],
) -> PartSpeakerSet {
    PartSpeakerSet { model_patterns, fitted_units }
}

/// 斯堪尼亞改裝零件表：門板、A 柱、頂部控制台與後牆，位置在各零件模型內量得，
/// 並經車主在駕駛室截圖確認；每件裝在內飾預留槽位。門板有絨面、格紋與原廠布面之分，
/// A 柱全有高音，頂部多為中央補聲、深色特別版改為兩端向下單元，後牆按環徑分大小。
const SCANIA_PGR_PARTS: &[PartSpeakerSet] = &[
    part_set(
        &[
            "/vehicle/truck/upgrade/doorpanel/scania_rcab_5s/doorpanels_tufted.pmd",
            "/vehicle/truck/upgrade/doorpanel/scania_rcab_5s/doorpanels_tufted_pluche_*",
        ],
        &[plain_unit(Role::Door, [-0.212, -0.056, 0.328]), plain_unit(Role::Door, [1.919, -0.056, 0.328])],
    ),
    part_set(
        &["/vehicle/truck/upgrade/doorpanel/scania_rcab_5s/doorpanels_tartan.pmd"],
        &[plain_unit(Role::Door, [-0.238, -0.064, 0.328]), plain_unit(Role::Door, [1.946, -0.064, 0.328])],
    ),
    part_set(
        &[
            "/vehicle/truck/upgrade/doorpanel/scania_rcab_5s/doorpanels.pmd",
            "/vehicle/truck/upgrade/doorpanel/scania_rcab_5s/doorpanels_alcantara.pmd",
            "/vehicle/truck/upgrade/doorpanel/scania_rcab_5s/doorpanels_dark_diamond.pmd",
            "/vehicle/truck/upgrade/doorpanel/scania_rcab_5s/doorpanels_pluche.pmd",
            "/vehicle/truck/upgrade/doorpanel/scania_rcab_5s/doorpanels_silver_g.pmd",
            "/vehicle/truck/upgrade/doorpanel/scania_rcab_5s/doorpanels_super70.pmd",
        ],
        &[plain_unit(Role::Door, [-0.262, -0.078, 0.317]), plain_unit(Role::Door, [1.971, -0.078, 0.317])],
    ),
    part_set(
        &["/vehicle/truck/upgrade/apilar/scania_rcab_5s/pilar_a*"],
        &[plain_unit(Role::Pillar, [-2.011, -0.144, 0.004]), plain_unit(Role::Pillar, [0.076, -0.144, 0.004])],
    ),
    part_set(
        &[
            "/vehicle/truck/upgrade/topconsole/scania_rcab_5s/bedconsole.pmd",
            "/vehicle/truck/upgrade/topconsole/scania_rcab_5s/bedconsole_custom.pmd",
            "/vehicle/truck/upgrade/topconsole/scania_rcab_5s/bedconsole_n.pmd",
            "/vehicle/truck/upgrade/topconsole/scania_rcab_5s/bedconsole_n_custom.pmd",
        ],
        &[plain_unit(Role::Centre, [0.019, -0.106, -0.278])],
    ),
    part_set(
        &["/vehicle/truck/upgrade/topconsole/scania_rcab_5s/bedconsole_f.pmd"],
        &[plain_unit(Role::Centre, [0.019, -0.134, -0.088])],
    ),
    part_set(
        &["/vehicle/truck/upgrade/topconsole/scania_rcab_5s/bedconsole_dark_diamond.pmd"],
        &[plain_unit(Role::Overhead, [-0.819, -0.163, -0.144]), plain_unit(Role::Overhead, [0.858, -0.163, -0.144])],
    ),
    part_set(
        &["/vehicle/truck/upgrade/rearwall/scania_rcab_5s/rearwall_interior_custom_7.pmd"],
        &[
            rear_unit(17.8, [-0.844, 0.021, -0.060]),
            rear_unit(17.8, [0.877, 0.021, -0.060]),
            rear_unit(13.1, [-0.672, 0.020, -0.058]),
            rear_unit(13.1, [0.704, 0.020, -0.058]),
            rear_unit(4.7, [-0.565, 0.020, -0.055]),
            rear_unit(4.7, [0.598, 0.020, -0.055]),
        ],
    ),
    part_set(
        &["/vehicle/truck/upgrade/rearwall/scania_rcab_5s/rearwall_interior_v8.pmd"],
        &[
            rear_unit(17.3, [-0.857, 0.124, -0.060]),
            rear_unit(17.3, [0.896, 0.124, -0.060]),
            rear_unit(13.4, [-0.664, 0.124, -0.060]),
            rear_unit(13.4, [0.703, 0.124, -0.060]),
        ],
    ),
    part_set(
        &["/vehicle/truck/upgrade/rearwall/scania_rcab_5s/rearwall_interior_dark_diamond.pmd"],
        &[
            rear_unit(17.3, [-0.857, 0.087, -0.161]),
            rear_unit(17.3, [0.896, 0.087, -0.161]),
            rear_unit(17.3, [-0.578, -0.258, -0.161]),
            rear_unit(17.3, [0.561, -0.258, -0.161]),
        ],
    ),
    part_set(
        &["/vehicle/truck/upgrade/rearwall/scania_rcab_5s/rearwall_interior_custom_4.pmd"],
        &[rear_unit(17.3, [-0.857, 0.124, -0.060]), rear_unit(17.3, [0.896, 0.124, -0.060])],
    ),
];

/// 雷諾 T 內飾整體模型表：A 柱頂高音與床上方後牆一對；新款另有門下低音，舊款沒有。
/// 左右軚互為鏡像，高低臥鋪喇叭相同，放置以遊戲預設頭部位置為原點。
/// 舊款主要由後牆發聲至高音分頻，新款由車門發聲、後牆作低音。
const RENAULT_T_PARTS: &[PartSpeakerSet] = &[
    part_set(
        &["/vehicle/truck/renault_t/interior/model.pmd"],
        &[
            plain_unit(Role::Pillar, [-0.330, 0.026, -0.799]),
            plain_unit(Role::Pillar, [1.730, 0.026, -0.799]),
            rear_unit(17.0, [0.288, -0.072, 0.825]),
            rear_unit(17.0, [1.112, -0.072, 0.825]),
        ],
    ),
    part_set(
        &["/vehicle/truck/renault_t/interior/uk/model_uk.pmd"],
        &[
            plain_unit(Role::Pillar, [-1.730, 0.026, -0.799]),
            plain_unit(Role::Pillar, [0.330, 0.026, -0.799]),
            rear_unit(17.0, [-1.112, -0.072, 0.825]),
            rear_unit(17.0, [-0.288, -0.072, 0.825]),
        ],
    ),
    part_set(
        &["/vehicle/truck/renault_t/interior/model_24/*"],
        &[
            plain_unit(Role::Door, [-0.316, -1.022, -0.636]),
            plain_unit(Role::Door, [1.716, -1.022, -0.636]),
            plain_unit(Role::Pillar, [-0.317, 0.026, -0.772]),
            plain_unit(Role::Pillar, [1.717, 0.026, -0.772]),
            rear_unit(17.0, [0.277, -0.075, 0.827]),
            rear_unit(17.0, [1.123, -0.075, 0.827]),
        ],
    ),
    // 電動版沿用新款內飾，模型內整體移位，駕駛室放置時抵銷；以下按移位後量得值記錄。
    part_set(
        &["/vehicle/truck/renault_etech_t/interior/model/etech.pmd"],
        &[
            plain_unit(Role::Door, [-0.311, -0.886, -0.593]),
            plain_unit(Role::Door, [1.721, -0.886, -0.593]),
            plain_unit(Role::Pillar, [-0.312, 0.161, -0.729]),
            plain_unit(Role::Pillar, [1.722, 0.161, -0.729]),
            rear_unit(17.0, [0.283, 0.061, 0.870]),
            rear_unit(17.0, [1.128, 0.061, 0.870]),
        ],
    ),
    part_set(
        &["/vehicle/truck/renault_etech_t/interior/uk/etech_uk.pmd"],
        &[
            plain_unit(Role::Door, [-1.721, -0.886, -0.593]),
            plain_unit(Role::Door, [0.311, -0.886, -0.593]),
            plain_unit(Role::Pillar, [-1.722, 0.161, -0.729]),
            plain_unit(Role::Pillar, [0.312, 0.161, -0.729]),
            rear_unit(17.0, [-1.128, 0.061, 0.870]),
            rear_unit(17.0, [-0.283, 0.061, 0.870]),
        ],
    ),
    part_set(
        &["/vehicle/truck/renault_t/interior/uk_24/*"],
        &[
            plain_unit(Role::Door, [-1.716, -1.022, -0.636]),
            plain_unit(Role::Door, [0.316, -1.022, -0.636]),
            plain_unit(Role::Pillar, [-1.717, 0.026, -0.772]),
            plain_unit(Role::Pillar, [0.317, 0.026, -0.772]),
            rear_unit(17.0, [-1.123, -0.075, 0.827]),
            rear_unit(17.0, [-0.277, -0.075, 0.827]),
        ],
    ),
];

/// 平治 Actros 舊款內飾表：每側門下低音與頭頂擱架前角單元，兩種飾面相同，左右軚鏡像；
/// 後角平板無喇叭網，不列入。高頂放置高度不同，故以內飾與預設頭部位置為準。
/// 車門負責低頻，擱架一對負責其餘前聲場。
const ACTROS_2009_PARTS: &[PartSpeakerSet] = &[
    part_set(
        &["/vehicle/truck/mercedes_actros_2009/interior/model.pmd"],
        &[
            plain_unit(Role::Door, [-0.370, -0.746, -0.692]),
            plain_unit(Role::Door, [1.920, -0.746, -0.692]),
            plain_unit(Role::Overhead, [-0.245, 0.435, -0.454]),
            plain_unit(Role::Overhead, [1.795, 0.429, -0.454]),
        ],
    ),
    part_set(
        &["/vehicle/truck/mercedes_actros_2009/interior/uk/model.pmd"],
        &[
            plain_unit(Role::Door, [-1.920, -0.746, -0.692]),
            plain_unit(Role::Door, [0.370, -0.746, -0.692]),
            plain_unit(Role::Overhead, [-1.795, 0.429, -0.454]),
            plain_unit(Role::Overhead, [0.245, 0.435, -0.454]),
        ],
    ),
];

/// DAF XF 舊款以內飾定義區分：各駕駛室 A 柱有高音、無門喇叭；超級太空駕駛室
/// 擱架側牆每側前後各一，太空駕駛室則在頭頂控制台有單一中央單元。左右軚鏡像。
/// 前對負責人聲、後對低頻、A 柱高頻；單一中央單元負責高頻以外兩聲道。
const DAF_XF_105_PARTS: &[PartSpeakerSet] = &[
    part_set(
        &[
            "/def/vehicle/truck/daf.xf/interior/standard.sii",
            "/def/vehicle/truck/daf.xf/interior/exclusive.sii",
        ],
        &[
            plain_unit(Role::Pillar, [-0.349, -0.168, -0.935]),
            plain_unit(Role::Pillar, [1.755, -0.168, -0.935]),
            plain_unit(Role::Overhead, [-0.238, 0.389, -0.339]),
            plain_unit(Role::Overhead, [1.647, 0.389, -0.339]),
            rear_unit(14.6, [-0.242, 0.389, 0.095]),
            rear_unit(14.6, [1.651, 0.389, 0.095]),
        ],
    ),
    part_set(
        &[
            "/def/vehicle/truck/daf.xf/interior/standard_uk.sii",
            "/def/vehicle/truck/daf.xf/interior/exclusive_uk.sii",
        ],
        &[
            plain_unit(Role::Pillar, [-1.755, -0.168, -0.935]),
            plain_unit(Role::Pillar, [0.349, -0.168, -0.935]),
            plain_unit(Role::Overhead, [-1.647, 0.389, -0.339]),
            plain_unit(Role::Overhead, [0.238, 0.389, -0.339]),
            rear_unit(14.6, [-1.651, 0.389, 0.095]),
            rear_unit(14.6, [0.242, 0.389, 0.095]),
        ],
    ),
    part_set(
        &[
            "/def/vehicle/truck/daf.xf/interior/space.sii",
            "/def/vehicle/truck/daf.xf/interior/space_ex.sii",
            "/def/vehicle/truck/daf.xf/interior/space_plus.sii",
            "/def/vehicle/truck/daf.xf/interior/space_plus_ex.sii",
        ],
        &[
            plain_unit(Role::Pillar, [-0.349, -0.168, -0.935]),
            plain_unit(Role::Pillar, [1.755, -0.168, -0.935]),
            plain_unit(Role::Centre, [-0.196, 0.394, -0.519]),
        ],
    ),
    part_set(
        &[
            "/def/vehicle/truck/daf.xf/interior/space_uk.sii",
            "/def/vehicle/truck/daf.xf/interior/space_ex_uk.sii",
            "/def/vehicle/truck/daf.xf/interior/space_plus_uk.sii",
            "/def/vehicle/truck/daf.xf/interior/space_plus_ex_uk.sii",
        ],
        &[
            plain_unit(Role::Pillar, [-1.755, -0.168, -0.935]),
            plain_unit(Role::Pillar, [0.349, -0.168, -0.935]),
            plain_unit(Role::Centre, [0.196, 0.394, -0.519]),
        ],
    ),
];

/// DAF XF Euro 六以內飾定義區分：各駕駛室門下低音與 A 柱高音；超級太空駕駛室
/// 擱架側牆每側前後各一，較低駕駛室在頭頂控制台有中央單元。左右軚按實測略有偏差，
/// 放置以內飾與預設頭部為準。擱架前單元人聲、後單元低音，中央單元作補聲。
const DAF_XF_EURO6_PARTS: &[PartSpeakerSet] = &[
    part_set(
        &[
            "/def/vehicle/truck/daf.xf_euro6/interior/standard.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/exclusive.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/stan_fl.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/excl_fl.sii",
        ],
        &[
            plain_unit(Role::Door, [-0.274, -0.735, -0.757]),
            plain_unit(Role::Door, [1.826, -0.735, -0.757]),
            plain_unit(Role::Pillar, [-0.311, -0.332, -0.893]),
            plain_unit(Role::Pillar, [1.863, -0.332, -0.894]),
            plain_unit(Role::Overhead, [-0.208, 0.308, -0.378]),
            plain_unit(Role::Overhead, [1.776, 0.308, -0.378]),
            rear_unit(13.0, [-0.222, 0.308, 0.159]),
            rear_unit(13.0, [1.790, 0.308, 0.159]),
        ],
    ),
    part_set(
        &[
            "/def/vehicle/truck/daf.xf_euro6/interior/standard_uk.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/exclusive_uk.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/stan_fl_uk.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/excl_fl_uk.sii",
        ],
        &[
            plain_unit(Role::Door, [-1.816, -0.735, -0.757]),
            plain_unit(Role::Door, [0.284, -0.735, -0.757]),
            plain_unit(Role::Pillar, [-1.853, -0.332, -0.894]),
            plain_unit(Role::Pillar, [0.321, -0.332, -0.893]),
            plain_unit(Role::Overhead, [-1.767, 0.308, -0.378]),
            plain_unit(Role::Overhead, [0.218, 0.308, -0.378]),
            rear_unit(13.0, [-1.781, 0.308, 0.159]),
            rear_unit(13.0, [0.231, 0.308, 0.159]),
        ],
    ),
    part_set(
        &[
            "/def/vehicle/truck/daf.xf_euro6/interior/standard_low.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/exclusive_low.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/stan_l_fl.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/excl_l_fl.sii",
        ],
        &[
            plain_unit(Role::Door, [-0.274, -0.735, -0.757]),
            plain_unit(Role::Door, [1.826, -0.735, -0.757]),
            plain_unit(Role::Pillar, [-0.311, -0.332, -0.893]),
            plain_unit(Role::Pillar, [1.863, -0.332, -0.894]),
            plain_unit(Role::Centre, [-0.109, 0.292, -0.505]),
        ],
    ),
    part_set(
        &[
            "/def/vehicle/truck/daf.xf_euro6/interior/standard_low_uk.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/exclusive_low_uk.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/stan_l_fl_uk.sii",
            "/def/vehicle/truck/daf.xf_euro6/interior/excl_l_fl_uk.sii",
        ],
        &[
            plain_unit(Role::Door, [-1.816, -0.735, -0.757]),
            plain_unit(Role::Door, [0.284, -0.735, -0.757]),
            plain_unit(Role::Pillar, [-1.853, -0.332, -0.894]),
            plain_unit(Role::Pillar, [0.321, -0.332, -0.893]),
            plain_unit(Role::Centre, [0.118, 0.292, -0.505]),
        ],
    ),
];

/// MAN TGX 初代以內飾定義區分：各駕駛室門下低音；最高駕駛室側牆高處另有中高單元
/// 與車頂角高音。A 柱矩形只是飾板，不列入。左右軚鏡像。
/// 最高款三路分工，其餘只靠車門全頻。
const MAN_TGX_PARTS: &[PartSpeakerSet] = &[
    part_set(
        &[
            "/def/vehicle/truck/man.tgx/interior/standard.sii",
            "/def/vehicle/truck/man.tgx/interior/exclusive.sii",
        ],
        &[
            plain_unit(Role::Door, [-0.322, -0.749, -0.617]),
            plain_unit(Role::Door, [1.897, -0.749, -0.617]),
            plain_unit(Role::Overhead, [-0.374, 0.346, -0.710]),
            plain_unit(Role::Overhead, [1.950, 0.346, -0.710]),
            plain_unit(Role::Pillar, [-0.381, 0.476, -0.887]),
            plain_unit(Role::Pillar, [1.956, 0.476, -0.887]),
        ],
    ),
    part_set(
        &[
            "/def/vehicle/truck/man.tgx/interior/standard_uk.sii",
            "/def/vehicle/truck/man.tgx/interior/exclusive_uk.sii",
        ],
        &[
            plain_unit(Role::Door, [0.322, -0.749, -0.617]),
            plain_unit(Role::Door, [-1.897, -0.749, -0.617]),
            plain_unit(Role::Overhead, [0.374, 0.346, -0.710]),
            plain_unit(Role::Overhead, [-1.950, 0.346, -0.710]),
            plain_unit(Role::Pillar, [0.381, 0.476, -0.887]),
            plain_unit(Role::Pillar, [-1.956, 0.476, -0.887]),
        ],
    ),
    part_set(
        &[
            "/def/vehicle/truck/man.tgx/interior/standard_low.sii",
            "/def/vehicle/truck/man.tgx/interior/standard_mid.sii",
            "/def/vehicle/truck/man.tgx/interior/exclusive_low.sii",
            "/def/vehicle/truck/man.tgx/interior/exclusive_mid.sii",
        ],
        &[plain_unit(Role::Door, [-0.322, -0.749, -0.617]), plain_unit(Role::Door, [1.897, -0.749, -0.617])],
    ),
    part_set(
        &[
            "/def/vehicle/truck/man.tgx/interior/standard_uk_low.sii",
            "/def/vehicle/truck/man.tgx/interior/standard_uk_mid.sii",
            "/def/vehicle/truck/man.tgx/interior/exclusive_uk_low.sii",
            "/def/vehicle/truck/man.tgx/interior/exclusive_uk_mid.sii",
        ],
        &[plain_unit(Role::Door, [0.322, -0.749, -0.617]), plain_unit(Role::Door, [-1.897, -0.749, -0.617])],
    ),
];

/// MAN TGX Euro 六以內飾模型區分：各駕駛室門下低音；其中一款車頂角另有高音，其餘沒有。
/// A 柱矩形只是飾板，不列入。左右軚鏡像。有高音者高頻交車頂角，否則車門全頻。
const MAN_TGX_EURO6_PARTS: &[PartSpeakerSet] = &[
    part_set(
        &[
            "/vehicle/truck/man_tgx_euro6/interior/cab_xl.pmd",
            "/vehicle/truck/man_tgx_euro6/interior/cab_xl_2019.pmd",
        ],
        &[
            plain_unit(Role::Door, [-0.305, -0.687, -0.646]),
            plain_unit(Role::Door, [1.791, -0.687, -0.646]),
            plain_unit(Role::Pillar, [-0.331, 0.269, -0.456]),
            plain_unit(Role::Pillar, [1.820, 0.269, -0.456]),
        ],
    ),
    part_set(
        &[
            "/vehicle/truck/man_tgx_euro6/interior/uk/cab_xl.pmd",
            "/vehicle/truck/man_tgx_euro6/interior/uk/cab_xl_2019.pmd",
        ],
        &[
            plain_unit(Role::Door, [0.305, -0.687, -0.646]),
            plain_unit(Role::Door, [-1.791, -0.687, -0.646]),
            plain_unit(Role::Pillar, [0.331, 0.269, -0.456]),
            plain_unit(Role::Pillar, [-1.820, 0.269, -0.456]),
        ],
    ),
    part_set(
        &["/vehicle/truck/man_tgx_euro6/interior/cab_xlx*", "/vehicle/truck/man_tgx_euro6/interior/cab_xxl*"],
        &[plain_unit(Role::Door, [-0.305, -0.687, -0.646]), plain_unit(Role::Door, [1.791, -0.687, -0.646])],
    ),
    part_set(
        &[
            "/vehicle/truck/man_tgx_euro6/interior/uk/cab_xlx*",
            "/vehicle/truck/man_tgx_euro6/interior/uk/cab_xxl*",
        ],
        &[plain_unit(Role::Door, [0.305, -0.687, -0.646]), plain_unit(Role::Door, [-1.791, -0.687, -0.646])],
    ),
];

// 該橫座標為實測值，並非常數近似。
#[allow(clippy::approx_constant)]
/// 雷諾 Premium 以內飾定義區分：每側車頂側牆門上方一隻，燈在其下，別無其他；
/// 低頂位置較高頂低。左右軚鏡像，低頂右軚按實測略偏。每隻播放本側全頻。
const RENAULT_PREMIUM_PARTS: &[PartSpeakerSet] = &[
    part_set(
        &[
            "/def/vehicle/truck/renault.premium/interior/standard_high.sii",
            "/def/vehicle/truck/renault.premium/interior/expensive.sii",
        ],
        &[plain_unit(Role::Overhead, [-0.314, 0.823, -0.130]), plain_unit(Role::Overhead, [1.667, 0.823, -0.130])],
    ),
    part_set(
        &[
            "/def/vehicle/truck/renault.premium/interior/standard.sii",
            "/def/vehicle/truck/renault.premium/interior/expensive_norm.sii",
        ],
        &[plain_unit(Role::Overhead, [-0.314, 0.455, -0.130]), plain_unit(Role::Overhead, [1.667, 0.455, -0.130])],
    ),
    part_set(
        &[
            "/def/vehicle/truck/renault.premium/interior/standard_high_uk.sii",
            "/def/vehicle/truck/renault.premium/interior/expensive_uk.sii",
        ],
        &[plain_unit(Role::Overhead, [-1.667, 0.823, -0.130]), plain_unit(Role::Overhead, [0.314, 0.823, -0.130])],
    ),
    part_set(
        &[
            "/def/vehicle/truck/renault.premium/interior/standard_uk.sii",
            "/def/vehicle/truck/renault.premium/interior/expensive_norm_uk.sii",
        ],
        &[plain_unit(Role::Overhead, [-1.663, 0.455, -0.130]), plain_unit(Role::Overhead, [0.318, 0.455, -0.130])],
    ),
];

/// Iveco Stralis 以內飾定義區分：頭頂控制台兩端各一；高頂乘客側牆高處另有一隻小高音，
/// 低頂沒有。左右軚鏡像，小單元在乘客側。乘客側高頻交小單元、其餘交控制台，
/// 司機側控制台全頻。
const IVECO_STRALIS_PARTS: &[PartSpeakerSet] = &[
    part_set(
        &[
            "/def/vehicle/truck/iveco.stralis/interior/standard.sii",
            "/def/vehicle/truck/iveco.stralis/interior/exclusive.sii",
        ],
        &[
            plain_unit(Role::Overhead, [-0.320, 0.459, -0.462]),
            plain_unit(Role::Overhead, [1.807, 0.459, -0.462]),
            plain_unit(Role::Pillar, [1.906, 0.895, -0.099]),
        ],
    ),
    part_set(
        &[
            "/def/vehicle/truck/iveco.stralis/interior/standard_uk.sii",
            "/def/vehicle/truck/iveco.stralis/interior/exclusive_uk.sii",
        ],
        &[
            plain_unit(Role::Overhead, [-1.807, 0.459, -0.462]),
            plain_unit(Role::Overhead, [0.320, 0.459, -0.462]),
            plain_unit(Role::Pillar, [-1.906, 0.895, -0.099]),
        ],
    ),
    part_set(
        &[
            "/def/vehicle/truck/iveco.stralis/interior/standard_low.sii",
            "/def/vehicle/truck/iveco.stralis/interior/exclusive_low.sii",
        ],
        &[plain_unit(Role::Overhead, [-0.320, 0.459, -0.462]), plain_unit(Role::Overhead, [1.807, 0.459, -0.462])],
    ),
    part_set(
        &[
            "/def/vehicle/truck/iveco.stralis/interior/standard_low_uk.sii",
            "/def/vehicle/truck/iveco.stralis/interior/exclusive_low_uk.sii",
        ],
        &[plain_unit(Role::Overhead, [-1.807, 0.459, -0.462]), plain_unit(Role::Overhead, [0.320, 0.459, -0.462])],
    ),
];

/// 喇叭來自零件的貨車（SDK 車型編號，可帶或不帶前綴）；客車亦然，其內飾以車身命名（見 [`coach`]）。
pub fn by_parts(id: &str) -> bool {
    let bare = id.strip_prefix("vehicle.").unwrap_or(id);
    const PART_TRUCK_IDS: &[&str] = &[
        "scania.5s",
        "renault.t",
        "renault.etech_t",
        "mercedes.actros",
        "daf.xf",
        "daf.xf_euro6",
        "man.tgx",
        "man.tgx_euro6",
        "renault.premium",
        "iveco.stralis",
    ];
    PART_TRUCK_IDS.contains(&bare)
}

/// 某零件模型（定義所寫的模型檔名）已知的喇叭，如有。
pub fn of_model(model: &str) -> Option<&'static [Unit]> {
    let tables: &[&[PartSpeakerSet]] = &[
        SCANIA_PGR_PARTS,
        RENAULT_T_PARTS,
        ACTROS_2009_PARTS,
        DAF_XF_105_PARTS,
        DAF_XF_EURO6_PARTS,
        MAN_TGX_PARTS,
        MAN_TGX_EURO6_PARTS,
        RENAULT_PREMIUM_PARTS,
        IVECO_STRALIS_PARTS,
    ];
    for table in tables {
        for part in *table {
            for pattern in part.model_patterns {
                let matched = match pattern.strip_suffix('*') {
                    Some(start) => model.starts_with(start),
                    None => model == *pattern,
                };
                if matched {
                    return Some(part.fitted_units);
                }
            }
        }
    }
    None
}

/// 零件單元放到駕駛室後：角色與尺寸（見 [`Unit`]）、屬貨車第幾件零件、駕駛室空間位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub role: Role,
    pub size: f32,
    pub part: usize,
    pub at: [f32; 3],
}

/// 已放置單元實際播放甚麼，由角色及同裝單元決定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Assignment {
    Door,
    Pillar,
    Overhead,
    Centre,
    /// 後牆本側最大單元：低音。
    RearBass,
    /// 較小者：後方補聲，輕而遲。
    RearFill,
    /// 高音尺寸（六厘米或以下）：補聲的高頻。
    RearHigh,
}

/// 後方補聲比前方遲多少（毫秒）：先聽見前方，音樂位置由前方定，補聲只令駕駛室顯得更大。
const REAR_FILL_DELAY_MS: f32 = 15.0;

// 單元播放哪一聲道：中央兩聲道，其餘按駕駛室中線分左右。
fn channel_of(candidate: &Placed) -> Channel {
    match candidate.role {
        Role::Centre => Channel::Both,
        _ if candidate.at[0] < 0.0 => Channel::Left,
        _ => Channel::Right,
    }
}

// 兩單元是否同屬一面後牆的同一側。
fn shares_wall(a: &Placed, b: &Placed) -> bool {
    a.role == b.role && a.part == b.part && channel_of(a) == channel_of(b)
}

// 單元的分工；後牆單元按其在同牆同側中的尺寸排位。
fn assignment_of(placed: &[Placed], candidate: &Placed) -> Assignment {
    match candidate.role {
        Role::Door => Assignment::Door,
        Role::Pillar => Assignment::Pillar,
        Role::Overhead => Assignment::Overhead,
        Role::Centre => Assignment::Centre,
        Role::Rear => {
            let biggest = placed
                .iter()
                .filter(|other| shares_wall(candidate, other))
                .map(|other| other.size)
                .fold(0.0, f32::max);
            if candidate.size >= biggest - 2.0 {
                Assignment::RearBass
            } else if candidate.size <= 6.0 {
                Assignment::RearHigh
            } else {
                Assignment::RearFill
            }
        }
    }
}

// 某側是否有某種分工：只計本側單元，中央單元兩側都計；
// 故只在一側有的單元（例如乘客側小高音）只交出該側聲音。查兩側時全計。
fn side_has(placed: &[Placed], wanted: Assignment, side: Channel) -> bool {
    placed.iter().any(|candidate| {
        let theirs = channel_of(candidate);
        assignment_of(placed, candidate) == wanted
            && (side == Channel::Both || theirs == side || theirs == Channel::Both)
    })
}

// 一側裝了哪些決定分頻的分工。
struct SidePresence {
    bass: bool,
    doors: bool,
    overhead: bool,
    pillar: bool,
}

fn presence_on(placed: &[Placed], side: Channel) -> SidePresence {
    SidePresence {
        bass: side_has(placed, Assignment::RearBass, side),
        doors: side_has(placed, Assignment::Door, side),
        overhead: side_has(placed, Assignment::Overhead, side),
        pillar: side_has(placed, Assignment::Pillar, side),
    }
}

// 單元的頻帶（下限、上限）：由本側同裝情況決定。
fn band_for(placed: &[Placed], candidate: &Placed, alone_centre: bool) -> (f32, f32) {
    let presence = presence_on(placed, channel_of(candidate));
    // 前聲場底部單元交棒給上方單元之處。
    let low_top = if presence.overhead {
        400.0
    } else if presence.pillar {
        2000.0
    } else {
        NO_LIMIT
    };
    // 後牆主單元：有車門時只作門下低音，無車門時接替車門本應播放的範圍。
    let rear_top = if presence.doors { 80.0 } else { low_top };
    match assignment_of(placed, candidate) {
        Assignment::RearBass => (NO_LIMIT, rear_top),
        Assignment::Door => (if presence.bass { 80.0 } else { NO_LIMIT }, low_top),
        // 由車門上限起，或無車門時由後牆低音上限起；下方全無時由最底起（單隻全頻）。
        Assignment::Overhead => (
            if presence.doors || presence.bass { 400.0 } else { NO_LIMIT },
            if presence.pillar { 4000.0 } else { NO_LIMIT },
        ),
        Assignment::Pillar => (if presence.overhead { 4000.0 } else { 2000.0 }, NO_LIMIT),
        // 前方高頻以下唯一單元（無車門、無頭頂一對、無後牆低音）：高頻以外全播，不減電平。
        Assignment::Centre if alone_centre => (NO_LIMIT, low_top),
        Assignment::Centre => (250.0, 4000.0),
        Assignment::RearFill => {
            let tweeter = placed
                .iter()
                .any(|other| shares_wall(candidate, other) && assignment_of(placed, other) == Assignment::RearHigh);
            (rear_top, if tweeter { 4000.0 } else { NO_LIMIT })
        }
        Assignment::RearHigh => (4000.0, NO_LIMIT),
    }
}

/// 由已裝好並放到駕駛室的單元組裝喇叭：每隻播本側聲音（中央播兩側），播甚麼視乎本側同裝了甚麼，
/// 未裝的佈局不參與。前聲場定音樂位置，每側頻率盡量來自一處：車門由最底（有後牆低音時由
/// 八十赫茲）至頭頂一對的四百赫茲、否則至 A 柱的二千赫茲，頭頂一對至 A 柱的四千赫茲
/// （下方全無時由最底起），A 柱播其餘；無 A 柱時最高者播至頂。中央補二百五十至四千赫茲、
/// 減六分貝；若它是前方高頻以下唯一單元，則高頻以外全播且不減。後牆按每側尺寸分工：最大者
/// 作八十赫茲以下低音（相差兩厘米內者亦然，故同尺寸一牆全作低音），較小者作後方補聲——
/// 中型播八十至四千赫茲（無高音時至頂）、減十分貝，高音尺寸播四千赫茲以上、減十二分貝，
/// 兩者皆遲 [`REAR_FILL_DELAY_MS`]。無車門時，後牆最大者接替車門範圍，補聲由此起，音樂來自
/// 後方，如原車如此設計。同側同分工者各減約三分貝。
pub fn assemble(placed: &[Placed]) -> Vec<Speaker> {
    let both_sides = presence_on(placed, Channel::Both);
    let alone_centre = !both_sides.doors && !both_sides.overhead && !both_sides.bass;
    placed
        .iter()
        .map(|placed_unit| {
            let (side, done) = (channel_of(placed_unit), assignment_of(placed, placed_unit));
            let sharing = placed
                .iter()
                .filter(|other| assignment_of(placed, other) == done && channel_of(other) == side)
                .count();
            let shared = if sharing > 1 { (-100.0 * (sharing as f32).log10()).round() / 10.0 } else { 0.0 };
            let (level, delay) = match done {
                Assignment::Centre if alone_centre => (0.0, 0.0),
                Assignment::Centre => (-6.0, 0.0),
                Assignment::RearFill => (-10.0 + shared, REAR_FILL_DELAY_MS),
                Assignment::RearHigh => (-12.0 + shared, REAR_FILL_DELAY_MS),
                _ => (shared, 0.0),
            };
            let (low, high) = band_for(placed, placed_unit, alone_centre);
            Speaker { delay, ..make_speaker([low, high], level, side, placed_unit.at) }
        })
        .collect()
}

// ── 駕駛員頭部 ────────────────────────────────────────────────────

/// 駕駛員頭部在駕駛室內的位置與朝向：座標為駕駛室空間（米），
/// `heading` 為向左轉的圈數、`pitch` 為向上仰的圈數，與遙測資料一致。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub heading: f32,
    pub pitch: f32,
}

/// 頭部座標是否落在駕駛室尺度之內（有限數值，且離原點不足 10 米）。
fn head_coordinate_plausible(value: f32) -> bool {
    value.is_finite() && value.abs() < 10.0
}

/// 頭部朝向是否合理（有限數值，且不超過一整圈）。
fn head_angle_plausible(value: f32) -> bool {
    value.is_finite() && value.abs() <= 1.0
}

impl Head {
    /// 由遙測資料取出頭部位置與朝向。
    pub fn of(telemetry: &westplay_shared::Telemetry) -> Self {
        Self {
            x: telemetry.head_x,
            y: telemetry.head_y,
            z: telemetry.head_z,
            heading: telemetry.head_heading,
            pitch: telemetry.head_pitch,
        }
    }

    /// 再多轉 `by` 圈（逆時針為正）：遊戲鏡頭隨軚盤轉動時的朝向。
    /// 結果環繞回一圈之內。
    pub fn turned(self, by: f32) -> Self {
        Self { heading: (self.heading + by).rem_euclid(1.0), ..self }
    }

    /// 是否為駕駛室內一個合理的位置與朝向（數值有限、尺度合乎駕駛室）。
    pub fn is_sound(&self) -> bool {
        [self.x, self.y, self.z].into_iter().all(head_coordinate_plausible)
            && [self.heading, self.pitch].into_iter().all(head_angle_plausible)
    }
}

// ── 音色均衡 ──────────────────────────────────────────────────────

/// 玩家的音色控制（駕駛室「設定 › 聲音」）：低、中、高三段各增減多少 dB，
/// 範圍為 [`Equalizer::MOST`] 以內。全車共用一份，作用於玩家播放的全部聲音，
/// 在分派到各喇叭之前（未知喇叭佈局的車款同樣適用）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Equalizer {
    pub bass: i8,
    pub mid: i8,
    pub treble: i8,
}

impl Equalizer {
    /// 每段可調的最大幅度（dB）：一般車載音響的音色範圍。
    pub const MOST: i8 = 6;

    /// 把三段各自收回 [`Equalizer::MOST`] 以內，超出部分截斷。
    pub fn clamped(self) -> Self {
        let [bass, mid, treble] =
            [self.bass, self.mid, self.treble].map(|db| db.clamp(-Self::MOST, Self::MOST));
        Self { bass, mid, treble }
    }
}

// ── 頻譜 ──────────────────────────────────────────────────────────

/// 讀取播放頁面量得的音樂頻譜（音色調整之後、分派喇叭之前），
/// 供駕駛室均衡器開啟時在曲線後方繪出：每條柱的響度（0 至 255），由低頻至高頻。
/// 只接受 `{"spectrum":[…]}` 形式：元素須為 0 至 255 的整數，
/// 條數不得多於 [`SPECTRUM_MOST`]，且不容許其他欄位；不合者一律回傳 `None`。
pub fn read_spectrum(message: &str) -> Option<Vec<u8>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct SpectrumPayload {
        spectrum: Vec<u8>,
    }
    match serde_json::from_str::<SpectrumPayload>(message) {
        Ok(payload) if payload.spectrum.len() <= SPECTRUM_MOST => Some(payload.spectrum),
        _ => None,
    }
}

/// 頻譜最多可有多少條柱（播放頁面實際送出 48 條）。
pub const SPECTRUM_MOST: usize = 64;

/// 把頻譜打包成送往駕駛室頁面的訊息：`{"type":"spectrum","bars":[…]}`。
pub fn spectrum_message(bars: &[u8]) -> String {
    serde_json::json!({ "type": "spectrum", "bars": bars }).to_string()
}

// ── 喇叭合理性檢查 ────────────────────────────────────────────────

/// 單隻喇叭是否合理：位置在車身尺度之內、頻段為可聽範圍且上下限有序
/// （上限為無上限標記時除外）、音量與延遲在合理範圍。
fn speaker_plausible(speaker: &Speaker) -> bool {
    let position_ok = speaker.at.iter().all(|v| v.is_finite() && v.abs() < 16.0);
    let band_values_ok =
        speaker.band.iter().all(|f| f.is_finite() && (0.0..=24_000.0).contains(f));
    let band_order_ok = speaker.band[1] == NO_LIMIT || speaker.band[0] < speaker.band[1];
    let level_ok = speaker.level.is_finite() && (-40.0..=12.0).contains(&speaker.level);
    let delay_ok = (0.0..=50.0).contains(&speaker.delay);
    position_ok && band_values_ok && band_order_ok && level_ok && delay_ok
}

/// 一組喇叭是否為一輛車可能有的佈局：數量不超過 [`MOST_SPEAKERS`]
/// （駕駛室的數隻，或客車整排的頭頂單元），且每隻本身合理。
pub fn are_sound(speakers: &[Speaker]) -> bool {
    speakers.len() <= MOST_SPEAKERS && speakers.iter().all(speaker_plausible)
}

/// 一輛車最多可有多少隻喇叭：最長客車車身的頭頂單元（28 隻）再預留數隻。
pub const MOST_SPEAKERS: usize = 32;

#[cfg(test)]
mod tests {
    use super::*;

    /// MAN Lion's Coach 駕駛員頭部在駕駛室內的位置（SDK 實測記錄）。
    const MAN_DRIVER_HEAD: [f32; 3] = [-0.685, -0.8, -2.3];

    // ── 測試共用工具 ──────────────────────────────────────────────

    /// 原廠固定佈局的全部車款（左右對稱與頻段銜接兩項測試共用）。
    fn stock_layouts() -> Vec<&'static [Speaker]> {
        vec![
            SCANIA_S_SET,
            SCANIA_R_SET,
            DAF_2021_SET,
            DAF_XD_SET,
            IVECO_SWAY_SET,
            VOLVO_FH_SET,
            MAN_TGX_2020_SET,
            ACTROS_2014_SET,
            SCANIA_R_2009_SET,
            VOLVO_FH16_2009_SET,
            RENAULT_MAGNUM_SET,
            IVECO_HIWAY_SET,
        ]
    }

    /// 某聲道實際播放的頻段，由低至高、去重；延遲播放的後方補聲不計
    /// （它與前方頻段重疊，只是較遲、較靜）。
    fn side_bands(speakers: &[Speaker], side: Channel) -> Vec<[f32; 2]> {
        let mut found: Vec<[f32; 2]> =
            speakers.iter().filter(|s| s.channel == side && s.delay == 0.0).map(|s| s.band).collect();
        found.sort_by(|a, b| a[0].total_cmp(&b[0]));
        found.dedup();
        found
    }

    #[test]
    fn each_coach_body_has_its_driver_pair_and_its_overhead_units() {
        for (id, axles, interior, overhead) in [
            ("vehicle.man.lions_24", 2, "standard_121h4", 24),
            ("vehicle.man.lions_24", 3, "standard_139h6", 28),
            ("vehicle.scania.touring_23", 2, "standard_129h4", 26),
            ("scania.touring_23", 3, "standard_137h6", 28),
            ("vehicle.volvo.9700_23", 3, "standard_143d6", 5),
        ] {
            let coach = coach(id, axles).expect(interior);
            assert_eq!(coach.interior, interior);
            let (driver, passengers) = (coach.driver_speakers(MAN_DRIVER_HEAD), coach.passenger_speakers(MAN_DRIVER_HEAD));
            assert_eq!((driver.len(), passengers.len()), (2, overhead), "{interior}");
            assert!(are_sound(&driver) && are_sound(&passengers), "{interior}");
            let channels = |speakers: &[Speaker]| speakers.iter().map(|s| s.channel).collect::<Vec<_>>();
            assert_eq!(channels(&driver), [Channel::Left, Channel::Right], "{interior}");
            for speaker in &passengers {
                let left = speaker.at[0] < MAN_DRIVER_HEAD[0];
                assert_eq!(speaker.channel, if left { Channel::Left } else { Channel::Right }, "{interior}");
                assert_eq!(speaker.band, OVERHEAD_BAND);
            }
        }
        assert!(coach("vehicle.volvo.9700_23", 2).is_none() && coach("vehicle.man.lions_24", 4).is_none());
        assert!(coach("vehicle.man.tgx_2020", 2).is_none());
        for id in ["vehicle.man.lions_24", "scania.touring_23", "vehicle.volvo.9700_23"] {
            assert!(!by_parts(id), "{id}");
        }
    }

    #[test]
    fn the_drivers_pair_reaches_the_head_at_once_and_as_loud() {
        let coach = coach("vehicle.scania.touring_23", 2).unwrap();
        let speakers = coach.driver_speakers(MAN_DRIVER_HEAD);
        let from_head = |s: &Speaker| range_from_origin([s.at[0] - MAN_DRIVER_HEAD[0], s.at[1] - MAN_DRIVER_HEAD[1], s.at[2] - MAN_DRIVER_HEAD[2]]);
        let arrival = |s: &Speaker| from_head(s) / SPEED_OF_SOUND * 1000.0 + s.delay;
        assert!((arrival(&speakers[0]) - arrival(&speakers[1])).abs() < 0.01);
        assert!(speakers[0].delay > 1.0 && speakers[1].delay == 0.0, "{speakers:?}");
        let heard = |s: &Speaker| s.level - 20.0 * from_head(s).log10();
        assert!((heard(&speakers[0]) - heard(&speakers[1])).abs() < 0.01);
        assert!(speakers.iter().all(|s| s.level <= 0.0 && s.band == [NO_LIMIT, NO_LIMIT]));
    }

    #[test]
    fn the_overhead_units_are_heard_later_the_further_back() {
        let coach = coach("vehicle.man.lions_24", 3).unwrap();
        let speakers = coach.passenger_speakers(MAN_DRIVER_HEAD);
        let nearest = speakers.iter().map(|s| s.delay).fold(f32::MAX, f32::min);
        assert_eq!(nearest, 0.0);
        let last = speakers.iter().max_by(|a, b| a.at[2].total_cmp(&b.at[2])).unwrap();
        assert!((25.0..40.0).contains(&last.delay), "{}", last.delay);
        assert!(speakers.iter().all(|s| s.level == 0.0));
    }

    #[test]
    fn knows_the_scania_s_by_its_id_with_or_without_the_prefix() {
        assert_eq!(in_truck("vehicle.scania.s_2016").map(<[_]>::len), Some(6));
        assert_eq!(in_truck("scania.s_2016"), in_truck("vehicle.scania.s_2016"));
        assert_eq!(in_truck("vehicle.daf.2021").map(<[_]>::len), Some(7));
        assert_eq!(in_truck("vehicle.new_daf.2021"), in_truck("vehicle.daf.2021"));
        assert_eq!(in_truck("vehicle.daf.xf_electric"), in_truck("vehicle.daf.2021"));
        assert_eq!(in_truck("vehicle.scania.s_2024e"), in_truck("vehicle.scania.s_2016"));
        assert_eq!(in_truck("vehicle.renault.t"), None);
        assert_eq!(in_truck("vehicle.iveco.sway").map(<[_]>::len), Some(4));
        assert_eq!(in_truck("vehicle.volvo.fh_2021").map(<[_]>::len), Some(4));
        assert_eq!(in_truck("vehicle.volvo.fh_2024"), in_truck("vehicle.volvo.fh_2021"));
        assert_eq!(in_truck("vehicle.volvo.fh16_2012"), in_truck("vehicle.volvo.fh_2021"));
        assert_eq!(in_truck("vehicle.volvo.fh16").map(<[_]>::len), Some(2));
        assert_eq!(in_truck("vehicle.man.tgx_2020").map(<[_]>::len), Some(6));
        assert_eq!(in_truck("vehicle.man.tgx"), None);
        assert_eq!(in_truck("vehicle.mercedes.actros2014").map(<[_]>::len), Some(6));
        assert_eq!(in_truck("vehicle.scania.r").map(<[_]>::len), Some(4));
        assert_eq!(in_truck("vehicle.renault.magnum").map(<[_]>::len), Some(4));
        assert_eq!(in_truck("vehicle.iveco.hiway").map(<[_]>::len), Some(4));
        assert_eq!(in_truck("vehicle.scania.streamline"), in_truck("scania.r"));
        assert_eq!(in_truck("vehicle.mercedes.actros"), None);
    }

    #[test]
    fn the_daf_xd_has_the_2021s_speakers_where_its_cabs_put_the_same_front() {
        let (xf, xd) = (in_truck("daf.2021").unwrap(), in_truck("vehicle.daf.xd").unwrap());
        assert_eq!(xf.len(), xd.len());
        for (xf, xd) in xf.iter().zip(xd) {
            assert_eq!((xf.band, xf.level, xf.channel, xf.at[0]), (xd.band, xd.level, xd.channel, xd.at[0]));
            assert!((xf.at[1] - 0.769 - xd.at[1]).abs() < 1e-4 && (xf.at[2] - 0.225 - xd.at[2]).abs() < 1e-4, "{xd:?}");
        }
    }

    #[test]
    fn the_scania_r_has_the_ss_speakers_where_its_cab_puts_the_same_interior() {
        let (s, r) = (in_truck("scania.s_2016").unwrap(), in_truck("vehicle.scania.r_2016").unwrap());
        assert_eq!(s.len(), r.len());
        for (s, r) in s.iter().zip(r) {
            assert_eq!((s.band, s.level, s.channel, s.at[0]), (r.band, r.level, r.channel, r.at[0]));
            assert!((s.at[1] - 0.156 - r.at[1]).abs() < 1e-4 && (s.at[2] - 0.001 - r.at[2]).abs() < 1e-4, "{r:?}");
        }
    }

    #[test]
    fn places_each_sides_speakers_on_its_side_of_the_cab() {
        for speakers in stock_layouts() {
            for speaker in speakers {
                match speaker.channel {
                    Channel::Left => assert!(speaker.at[0] < -0.3, "{speaker:?}"),
                    Channel::Right => assert!(speaker.at[0] > 0.3, "{speaker:?}"),
                    Channel::Both => assert!(speaker.at[0].abs() < 0.3, "{speaker:?}"),
                }
            }
            let apart = |s: &Speaker| speakers == ACTROS_2014_SET && s.band == [400.0, 4000.0];
            for left in speakers.iter().filter(|s| s.channel == Channel::Left && !apart(s)) {
                let mirrored = |right: &&Speaker| {
                    right.channel == Channel::Right
                        && right.band == left.band
                        && right.level == left.level
                        && (left.at[0] + right.at[0]).abs() < 1e-6
                        && left.at[1..] == right.at[1..]
                };
                assert!(speakers.iter().any(|right| mirrored(&right)), "{left:?}");
            }
            assert!(are_sound(speakers));
        }
    }

    #[test]
    fn reads_only_a_spectrum_of_bars() {
        assert_eq!(read_spectrum(r#"{"spectrum":[0,12,255]}"#), Some(vec![0, 12, 255]));
        assert_eq!(read_spectrum(r#"{"spectrum":[]}"#), Some(vec![]));
        assert_eq!(read_spectrum(r#"{"spectrum":[256]}"#), None);
        assert_eq!(read_spectrum(r#"{"spectrum":[-1]}"#), None);
        assert_eq!(read_spectrum(&format!(r#"{{"spectrum":{:?}}}"#, vec![1u8; SPECTRUM_MOST + 1])), None);
        assert_eq!(read_spectrum(r#"{"spectrum":[1],"title":"x"}"#), None);
        assert_eq!(read_spectrum(r#"{"ready":true}"#), None);
        assert_eq!(spectrum_message(&[3, 4]), r#"{"bars":[3,4],"type":"spectrum"}"#);
    }

    #[test]
    fn keeps_the_tone_within_a_car_stereos_range() {
        let wild = Equalizer { bass: -40, mid: 3, treble: 100 };
        assert_eq!(wild.clamped(), Equalizer { bass: -6, mid: 3, treble: 6 });
        assert_eq!(Equalizer::default().clamped(), Equalizer::default());
    }

    #[test]
    fn takes_only_a_head_in_a_cab() {
        let head = Head { x: 0.0, y: 0.3, z: 0.1, heading: 0.05, pitch: -0.02 };
        assert!(head.is_sound());
        assert!(!Head { x: f32::NAN, ..head }.is_sound() && !Head { y: 1e9, ..head }.is_sound());
        let bass = make_speaker([NO_LIMIT, 100.0], 0.0, Channel::Both, [0.0, 1.0, 0.0]);
        assert!(are_sound(&[bass]));
        assert!(!are_sound(&[Speaker { at: [f32::INFINITY, 0.0, 0.0], ..bass }]));
        assert!(!are_sound(&[Speaker { band: [400.0, 60.0], ..bass }]));
        assert!(!are_sound(&[Speaker { level: f32::NAN, ..bass }]) && !are_sound(&[Speaker { level: 40.0, ..bass }]));
    }

    #[test]
    fn splits_each_sides_sound_without_overlap() {
        for speakers in stock_layouts() {
            let mut bands: Vec<[f32; 2]> = speakers
                .iter()
                .filter(|s| s.channel == Channel::Left || (s.channel == Channel::Both && s.band[0] == NO_LIMIT))
                .map(|s| s.band)
                .collect();
            bands.sort_by(|a, b| a[0].total_cmp(&b[0]));
            bands.dedup();
            assert!(bands.windows(2).all(|pair| pair[0][1] == pair[1][0]), "{bands:?}");
            assert_eq!(bands.last().unwrap()[1], NO_LIMIT);
        }
    }

    /// 以指定零件組合（槽位與模型檔名）組裝 PGR 喇叭，位置按其「Treated new gauges GPS」內裝的槽位定位點放置。
    fn pgr(parts: &[(&str, &str)]) -> Vec<Speaker> {
        const HEAD: [f32; 3] = [-0.699, 1.151, -0.373];
        let mut placed = Vec::new();
        for (part, (slot, file)) in parts.iter().enumerate() {
            let (folder, at) = match *slot {
                "doorpanel" => ("doorpanel", [-0.157, -0.547, -0.288]),
                "apilar" => ("apilar", [1.665, 0.0, -0.742]),
                "topconsole" => ("topconsole", [0.678, 0.390, -0.458]),
                _ => ("rearwall", [0.681, -0.025, 1.115]),
            };
            let model = format!("/vehicle/truck/upgrade/{folder}/scania_rcab_5s/{file}.pmd");
            let units = of_model(&model).unwrap_or_else(|| panic!("{model}"));
            placed.extend(units.iter().map(|u| Placed {
                role: u.role,
                size: u.size,
                part,
                at: [0, 1, 2].map(|i| HEAD[i] + at[i] + u.at[i]),
            }));
        }
        assemble(&placed)
    }

    #[test]
    fn knows_the_pgrs_parts_by_their_models() {
        let model = |folder: &str, file: &str| format!("/vehicle/truck/upgrade/{folder}/scania_rcab_5s/{file}.pmd");
        assert_eq!(of_model(&model("doorpanel", "doorpanels_tufted_pluche_red")).map(<[_]>::len), Some(2));
        assert_eq!(of_model(&model("apilar", "pilar_a_leather_vents_top_b_p")).map(<[_]>::len), Some(2));
        assert_eq!(of_model(&model("rearwall", "rearwall_interior_custom_7")).map(<[_]>::len), Some(6));
        for (folder, file) in [
            ("topconsole", "bedconsole_4s_custom"),
            ("topconsole", "bedconsole_h"),
            ("rearwall", "rearwall_interior_custom"),
            ("door", "doors"),
        ] {
            assert_eq!(of_model(&model(folder, file)), None, "{file}");
        }
        assert!(by_parts("vehicle.scania.5s") && by_parts("scania.5s") && !by_parts("vehicle.scania.s_2016"));
    }

    #[test]
    fn places_the_pgrs_speakers_where_its_parts_have_them() {
        let speakers = pgr(&[
            ("doorpanel", "doorpanels_tufted"),
            ("apilar", "pilar_a_leather_vents_top_b"),
            ("topconsole", "bedconsole_custom"),
        ]);
        let at = |channel: Channel, band: [f32; 2]| {
            let found = speakers.iter().find(|s| s.channel == channel && s.band == band);
            found.map(|s| s.at.map(|v| (v * 1000.0).round() / 1000.0))
        };
        assert_eq!(at(Channel::Left, [NO_LIMIT, 2000.0]), Some([-1.068, 0.548, -0.333]));
        assert_eq!(at(Channel::Right, [NO_LIMIT, 2000.0]), Some([1.063, 0.548, -0.333]));
        assert_eq!(at(Channel::Left, [2000.0, NO_LIMIT]), Some([-1.045, 1.007, -1.111]));
        assert_eq!(at(Channel::Both, [250.0, 4000.0]), Some([-0.002, 1.435, -1.109]));
        assert_eq!(speakers.iter().find(|s| s.channel == Channel::Both).map(|s| s.level), Some(-6.0));
        assert_eq!(speakers.len(), 5);

        let speakers = pgr(&[
            ("doorpanel", "doorpanels"),
            ("apilar", "pilar_a"),
            ("topconsole", "bedconsole"),
            ("int_rearwall", "rearwall_interior_v8"),
        ]);
        let rear: Vec<&Speaker> = speakers.iter().filter(|s| s.band == [NO_LIMIT, 80.0]).collect();
        assert_eq!(rear.len(), 2);
        assert!(rear.iter().all(|s| s.level == 0.0 && s.delay == 0.0 && (s.at[2] - 0.682).abs() < 0.002), "{rear:?}");
        assert!(rear.iter().any(|s| s.channel == Channel::Left && (s.at[0] + 0.875).abs() < 0.002));
        let fill: Vec<&Speaker> = speakers.iter().filter(|s| s.delay > 0.0).collect();
        assert_eq!(fill.len(), 2);
        assert!(fill.iter().all(|s| s.band == [80.0, NO_LIMIT] && s.level == -10.0 && s.delay == REAR_FILL_DELAY_MS), "{fill:?}");
        assert!(fill.iter().any(|s| s.channel == Channel::Left && (s.at[0] + 0.682).abs() < 0.002));
        assert!(speakers.iter().any(|s| s.band == [80.0, 2000.0] && s.level == 0.0));

        let speakers = pgr(&[
            ("doorpanel", "doorpanels_tufted"),
            ("apilar", "pilar_a"),
            ("int_rearwall", "rearwall_interior_custom_7"),
        ]);
        let left = |band: [f32; 2]| speakers.iter().find(|s| s.channel == Channel::Left && s.band == band).copied();
        let (bass, fill, high) =
            (left([NO_LIMIT, 80.0]).unwrap(), left([80.0, 4000.0]).unwrap(), left([4000.0, NO_LIMIT]).unwrap());
        assert_eq!((bass.level, bass.delay), (0.0, 0.0));
        assert_eq!((fill.level, fill.delay), (-10.0, REAR_FILL_DELAY_MS));
        assert_eq!((high.level, high.delay), (-12.0, REAR_FILL_DELAY_MS));
        assert!((high.at[0] + 0.583).abs() < 0.002, "{high:?}");
        assert_eq!(speakers.len(), 10);

        for (wall, each) in [("rearwall_interior_dark_diamond", -3.0), ("rearwall_interior_custom_4", 0.0)] {
            let speakers = pgr(&[("doorpanel", "doorpanels"), ("apilar", "pilar_a"), ("int_rearwall", wall)]);
            assert!(speakers.iter().all(|s| s.delay == 0.0), "{wall}");
            let rear: Vec<&Speaker> = speakers.iter().filter(|s| s.band == [NO_LIMIT, 80.0]).collect();
            assert!(!rear.is_empty() && rear.iter().all(|s| s.level == each), "{wall}: {rear:?}");
        }

        let speakers = pgr(&[
            ("doorpanel", "doorpanels_dark_diamond"),
            ("apilar", "pilar_a_dark_diamond"),
            ("topconsole", "bedconsole_dark_diamond"),
            ("int_rearwall", "rearwall_interior_dark_diamond"),
        ]);
        let split = vec![[NO_LIMIT, 80.0], [80.0, 400.0], [400.0, 4000.0], [4000.0, NO_LIMIT]];
        assert_eq!(side_bands(&speakers, Channel::Left), split);
        assert_eq!(side_bands(&speakers, Channel::Right), split);
        assert!(speakers.iter().all(|s| s.channel != Channel::Both));
    }

    #[test]
    fn every_pgr_configuration_splits_each_side_and_places_it_on_its_side() {
        let doors = ["doorpanels", "doorpanels_tufted", "doorpanels_tartan"];
        let consoles = [None, Some("bedconsole_n"), Some("bedconsole_dark_diamond")];
        let walls = [
            None,
            Some("rearwall_interior_v8"),
            Some("rearwall_interior_custom_4"),
            Some("rearwall_interior_custom_7"),
            Some("rearwall_interior_dark_diamond"),
        ];
        for door in doors {
            for console in consoles {
                for wall in walls {
                    let mut parts = vec![("doorpanel", door), ("apilar", "pilar_a_tartan_vents")];
                    parts.extend(console.map(|file| ("topconsole", file)));
                    parts.extend(wall.map(|file| ("int_rearwall", file)));
                    let speakers = pgr(&parts);
                    assert!(are_sound(&speakers), "{parts:?}");
                    for side in [Channel::Left, Channel::Right] {
                        let bands = side_bands(&speakers, side);
                        assert_eq!(bands.first().map(|b| b[0]), Some(NO_LIMIT), "{parts:?}");
                        assert!(bands.windows(2).all(|pair| pair[0][1] == pair[1][0]), "{parts:?}: {bands:?}");
                        assert_eq!(bands.last().map(|b| b[1]), Some(NO_LIMIT), "{parts:?}");
                    }
                    for speaker in &speakers {
                        match speaker.channel {
                            Channel::Left => assert!(speaker.at[0] < -0.5, "{speaker:?}"),
                            Channel::Right => assert!(speaker.at[0] > 0.5, "{speaker:?}"),
                            Channel::Both => assert!(speaker.at[0].abs() < 0.3, "{speaker:?}"),
                        }
                    }
                }
            }
        }
    }

    /// Renault T 指定內裝（`interior/` 下的模型檔）的喇叭，由預設頭部位置放置。
    fn renault_t(model: &str, head: [f32; 3]) -> Vec<Speaker> {
        renault_t_model(&format!("renault_t/interior/{model}"), head)
    }

    /// 指定內裝模型（`/vehicle/truck/` 下的路徑）的喇叭，由預設頭部位置放置。
    fn renault_t_model(model: &str, head: [f32; 3]) -> Vec<Speaker> {
        let model = format!("/vehicle/truck/{model}");
        let units = of_model(&model).unwrap_or_else(|| panic!("{model}"));
        let placed: Vec<Placed> = units
            .iter()
            .map(|u| Placed { role: u.role, size: u.size, part: 0, at: [0, 1, 2].map(|i| head[i] + u.at[i]) })
            .collect();
        assemble(&placed)
    }

    /// Renault T 低頂臥鋪的預設頭部位置，及右軚版的鏡像位置。
    const T_HEAD: [f32; 3] = [-0.7, 1.387, 0.545];
    const T_HEAD_UK: [f32; 3] = [0.7, 1.387, 0.545];

    #[test]
    fn knows_the_renault_ts_interiors_by_their_models() {
        assert!(by_parts("vehicle.renault.t") && by_parts("renault.t"));
        let units = |file: &str| of_model(&format!("/vehicle/truck/renault_t/interior/{file}")).map(<[_]>::len);
        assert_eq!(units("model.pmd"), Some(4));
        assert_eq!(units("uk/model_uk.pmd"), Some(4));
        for file in ["antracite_sl_24", "antracite_slh_24", "carbon_sl_24", "carbon_slh_24"] {
            assert_eq!(units(&format!("model_24/{file}.pmd")), Some(6), "{file}");
            assert_eq!(units(&format!("uk_24/{file}.pmd")), Some(6), "{file}");
        }
        assert_eq!(units("anim.pmd"), None);
    }

    #[test]
    fn plays_the_older_renault_t_from_its_back_wall_and_2024s_from_its_doors() {
        let speakers = renault_t("model.pmd", T_HEAD);
        assert_eq!(speakers.len(), 4);
        for side in [Channel::Left, Channel::Right] {
            assert_eq!(side_bands(&speakers, side), vec![[NO_LIMIT, 2000.0], [2000.0, NO_LIMIT]]);
        }
        let rear = speakers.iter().find(|s| s.channel == Channel::Left && s.band == [NO_LIMIT, 2000.0]).unwrap();
        assert!(rear.at.iter().zip([-0.412, 1.315, 1.370]).all(|(a, b)| (a - b).abs() < 1e-3), "{rear:?}");
        assert!(speakers.iter().all(|s| s.level == 0.0 && s.delay == 0.0));

        let speakers = renault_t("model_24/antracite_slh_24.pmd", T_HEAD);
        assert_eq!(speakers.len(), 6);
        for side in [Channel::Left, Channel::Right] {
            assert_eq!(side_bands(&speakers, side), vec![[NO_LIMIT, 80.0], [80.0, 2000.0], [2000.0, NO_LIMIT]]);
        }
        let door = speakers.iter().find(|s| s.channel == Channel::Left && s.band == [80.0, 2000.0]).unwrap();
        assert!(door.at.iter().zip([-1.016, 0.365, -0.091]).all(|(a, b)| (a - b).abs() < 1e-3), "{door:?}");
    }

    #[test]
    fn plays_the_actros_2009_from_its_doors_and_its_shelfs_corners() {
        assert!(by_parts("vehicle.mercedes.actros"));
        for (model, head) in [
            ("mercedes_actros_2009/interior/model.pmd", [-0.748, 1.348, 0.397]),
            ("mercedes_actros_2009/interior/uk/model.pmd", [0.748, 1.348, 0.397]),
        ] {
            let speakers = renault_t_model(model, head);
            assert_eq!(speakers.len(), 4);
            for side in [Channel::Left, Channel::Right] {
                assert_eq!(side_bands(&speakers, side), vec![[NO_LIMIT, 400.0], [400.0, NO_LIMIT]], "{model}");
            }
            for speaker in &speakers {
                match speaker.channel {
                    Channel::Left => assert!(speaker.at[0] < -0.9, "{speaker:?}"),
                    _ => assert!(speaker.at[0] > 0.9, "{speaker:?}"),
                }
            }
        }
    }

    /// 以零件模型（或定義檔路徑）查得單元後，由預設頭部位置放置組裝。
    fn placed(key: &str, head: [f32; 3]) -> Vec<Speaker> {
        let units = of_model(key).unwrap_or_else(|| panic!("{key}"));
        let placed: Vec<Placed> = units
            .iter()
            .map(|u| Placed { role: u.role, size: u.size, part: 0, at: [0, 1, 2].map(|i| head[i] + u.at[i]) })
            .collect();
        assemble(&placed)
    }

    #[test]
    fn plays_the_daf_xf_105_as_each_cab_has_its_speakers() {
        assert!(by_parts("vehicle.daf.xf"));
        let def = |file: &str| format!("/def/vehicle/truck/daf.xf/interior/{file}.sii");
        for (side, uk) in [(-0.706, ""), (0.706, "_uk")] {
            let head = [side, 1.417, 0.386];
            for interior in ["standard", "exclusive"] {
                let speakers = placed(&def(&format!("{interior}{uk}")), head);
                assert_eq!(speakers.len(), 6);
                for channel in [Channel::Left, Channel::Right] {
                    let split = vec![[NO_LIMIT, 400.0], [400.0, 4000.0], [4000.0, NO_LIMIT]];
                    assert_eq!(side_bands(&speakers, channel), split, "{interior}{uk}");
                }
            }
            for interior in ["space", "space_ex", "space_plus", "space_plus_ex"] {
                let speakers = placed(&def(&format!("{interior}{uk}")), head);
                let centre: Vec<&Speaker> = speakers.iter().filter(|s| s.channel == Channel::Both).collect();
                assert_eq!(centre.len(), 1, "{interior}{uk}");
                assert_eq!((centre[0].band, centre[0].level), ([NO_LIMIT, 2000.0], 0.0));
                assert!(speakers.iter().filter(|s| s.channel != Channel::Both).all(|s| s.band == [2000.0, NO_LIMIT]));
                assert!(are_sound(&speakers));
            }
        }
        assert_eq!(of_model("/vehicle/truck/daf_xf/interior/model.pmd"), None);
    }

    #[test]
    fn plays_the_daf_xf_euro6_as_each_cab_has_its_speakers() {
        assert!(by_parts("vehicle.daf.xf_euro6"));
        let def = |file: &str| format!("/def/vehicle/truck/daf.xf_euro6/interior/{file}.sii");
        for (head, uk) in [([-0.775, 1.562, 0.297], ""), ([0.728, 1.444, 0.342], "_uk")] {
            for interior in ["standard", "exclusive", "stan_fl", "excl_fl"] {
                let speakers = placed(&def(&format!("{interior}{uk}")), head);
                assert_eq!(speakers.len(), 8, "{interior}{uk}");
                let split = vec![[NO_LIMIT, 80.0], [80.0, 400.0], [400.0, 4000.0], [4000.0, NO_LIMIT]];
                for channel in [Channel::Left, Channel::Right] {
                    assert_eq!(side_bands(&speakers, channel), split, "{interior}{uk}");
                }
                assert!(speakers.iter().all(|s| (s.at[0] < 0.0) == (s.channel == Channel::Left)), "{interior}{uk}");
            }
            for interior in ["standard_low", "exclusive_low", "stan_l_fl", "excl_l_fl"] {
                let speakers = placed(&def(&format!("{interior}{uk}")), head);
                assert_eq!(speakers.len(), 5, "{interior}{uk}");
                for channel in [Channel::Left, Channel::Right] {
                    assert_eq!(side_bands(&speakers, channel), vec![[NO_LIMIT, 2000.0], [2000.0, NO_LIMIT]], "{interior}{uk}");
                }
                let centre = speakers.iter().find(|s| s.channel == Channel::Both).unwrap();
                assert_eq!((centre.band, centre.level), ([250.0, 4000.0], -6.0));
                let drivers_side = if uk.is_empty() { centre.at[0] < -0.8 } else { centre.at[0] > 0.8 };
                assert!(drivers_side, "{centre:?}");
            }
        }
    }

    #[test]
    fn plays_the_man_tgx_as_each_cab_has_its_speakers() {
        assert!(by_parts("vehicle.man.tgx"));
        let def = |file: &str| format!("/def/vehicle/truck/man.tgx/interior/{file}.sii");
        for (side, uk) in [(-0.795, ""), (0.795, "_uk")] {
            let head = [side, 1.412, 0.513];
            for interior in ["standard", "exclusive"] {
                let speakers = placed(&def(&format!("{interior}{uk}")), head);
                for channel in [Channel::Left, Channel::Right] {
                    let split = vec![[NO_LIMIT, 400.0], [400.0, 4000.0], [4000.0, NO_LIMIT]];
                    assert_eq!(side_bands(&speakers, channel), split, "{interior}{uk}");
                }
            }
            for interior in ["standard_low", "standard_mid", "exclusive_low", "exclusive_mid"] {
                let file = if uk.is_empty() { interior.to_owned() } else { interior.replacen('_', "_uk_", 1) };
                let speakers = placed(&def(&file), head);
                assert_eq!(speakers.len(), 2, "{file}");
                assert!(speakers.iter().all(|s| s.band == [NO_LIMIT, NO_LIMIT]), "{file}");
            }
        }
    }

    #[test]
    fn plays_the_man_tgx_euro6_as_each_cab_has_its_speakers() {
        assert!(by_parts("vehicle.man.tgx_euro6"));
        let model = |file: &str| format!("/vehicle/truck/man_tgx_euro6/interior/{file}.pmd");
        for (side, uk) in [(-0.743, ""), (0.743, "uk/")] {
            let head = [side, 1.4, 0.5];
            for file in ["cab_xl", "cab_xl_2019"] {
                let speakers = placed(&model(&format!("{uk}{file}")), head);
                for channel in [Channel::Left, Channel::Right] {
                    assert_eq!(side_bands(&speakers, channel), vec![[NO_LIMIT, 2000.0], [2000.0, NO_LIMIT]], "{uk}{file}");
                }
            }
            for file in ["cab_xlx", "cab_xlx_2019", "cab_xxl", "cab_xxl_2019"] {
                let speakers = placed(&model(&format!("{uk}{file}")), head);
                assert_eq!(speakers.len(), 2, "{uk}{file}");
                assert!(speakers.iter().all(|s| s.band == [NO_LIMIT, NO_LIMIT]), "{uk}{file}");
            }
        }
    }

    #[test]
    fn plays_the_renault_premium_from_its_one_unit_a_side_up_in_either_roof() {
        assert!(by_parts("vehicle.renault.premium"));
        let def = |file: &str| format!("/def/vehicle/truck/renault.premium/interior/{file}.sii");
        let height = |file: &str, head: [f32; 3]| {
            let speakers = placed(&def(file), head);
            assert_eq!(speakers.len(), 2, "{file}");
            for channel in [Channel::Left, Channel::Right] {
                assert_eq!(side_bands(&speakers, channel), vec![[NO_LIMIT, NO_LIMIT]], "{file}");
            }
            speakers[0].at[1]
        };
        let (eu, uk) = ([-0.720, 1.142, 0.459], [0.720, 1.142, 0.459]);
        for (high, low, head) in [("standard_high", "standard", eu), ("expensive_uk", "expensive_norm_uk", uk)] {
            assert!((height(high, head) - height(low, head) - 0.368).abs() < 1e-3);
        }
    }

    #[test]
    fn plays_the_iveco_stralis_from_its_console_and_the_passengers_small_unit() {
        assert!(by_parts("vehicle.iveco.stralis"));
        let def = |file: &str| format!("/def/vehicle/truck/iveco.stralis/interior/{file}.sii");
        for (side, uk, passenger, driver) in
            [(-0.745, "", Channel::Right, Channel::Left), (0.745, "_uk", Channel::Left, Channel::Right)]
        {
            let head = [side, 1.254, 0.452];
            for interior in ["standard", "exclusive"] {
                let speakers = placed(&def(&format!("{interior}{uk}")), head);
                assert_eq!(speakers.len(), 3, "{interior}{uk}");
                assert_eq!(side_bands(&speakers, passenger), vec![[NO_LIMIT, 4000.0], [4000.0, NO_LIMIT]], "{interior}{uk}");
                assert_eq!(side_bands(&speakers, driver), vec![[NO_LIMIT, NO_LIMIT]], "{interior}{uk}");
            }
            for interior in ["standard_low", "exclusive_low"] {
                let speakers = placed(&def(&format!("{interior}{uk}")), head);
                assert_eq!(speakers.len(), 2, "{interior}{uk}");
                assert!(speakers.iter().all(|s| s.band == [NO_LIMIT, NO_LIMIT]), "{interior}{uk}");
            }
        }
    }

    #[test]
    fn the_e_tech_t_plays_as_a_2024_low_sleeper() {
        assert!(by_parts("vehicle.renault.etech_t"));
        for (etech, t, side) in [
            ("renault_etech_t/interior/model/etech.pmd", "renault_t/interior/model_24/antracite_sl_24.pmd", -0.705),
            ("renault_etech_t/interior/uk/etech_uk.pmd", "renault_t/interior/uk_24/antracite_sl_24.pmd", 0.705),
        ] {
            let etech = renault_t_model(etech, [side, 1.251, 0.502]);
            let t = renault_t_model(t, [side / 0.705 * 0.7, 1.387, 0.545]);
            assert_eq!(etech.len(), t.len());
            for (a, b) in etech.iter().zip(&t) {
                assert_eq!((a.band, a.channel), (b.band, b.channel));
                assert!((0..3).all(|k| (a.at[k] - b.at[k]).abs() < 0.002), "{a:?} against {b:?}");
            }
        }
    }

    #[test]
    fn places_every_renault_t_interiors_speakers_on_their_sides_mirrored() {
        for (model, head) in [
            ("model.pmd", T_HEAD),
            ("uk/model_uk.pmd", T_HEAD_UK),
            ("model_24/carbon_sl_24.pmd", T_HEAD),
            ("uk_24/carbon_sl_24.pmd", T_HEAD_UK),
        ] {
            let speakers = renault_t(model, head);
            assert!(are_sound(&speakers), "{model}");
            for left in speakers.iter().filter(|s| s.channel == Channel::Left) {
                assert!(left.at[0] < -0.3, "{model}: {left:?}");
                let mirrored = |right: &&Speaker| {
                    right.channel == Channel::Right
                        && right.band == left.band
                        && (left.at[0] + right.at[0]).abs() < 1e-3
                        && left.at[1..] == right.at[1..]
                };
                assert!(speakers.iter().any(|right| mirrored(&right)), "{model}: {left:?}");
            }
        }
        assert_eq!(renault_t("uk/model_uk.pmd", T_HEAD_UK).len(), renault_t("model.pmd", T_HEAD).len());
    }

    // ── 新增邊界測試 ──────────────────────────────────────────────

    #[test]
    fn spectrum_length_and_shape_boundaries() {
        // 恰好上限條數收得下，內容原樣保留。
        let full = format!(r#"{{"spectrum":{:?}}}"#, vec![7u8; SPECTRUM_MOST]);
        assert_eq!(read_spectrum(&full), Some(vec![7u8; SPECTRUM_MOST]));
        // 兩端值 0 與 255 均合法。
        assert_eq!(read_spectrum(r#"{"spectrum":[0,255]}"#), Some(vec![0, 255]));
        // 小數、字串、非 JSON 一律拒絕。
        assert_eq!(read_spectrum(r#"{"spectrum":[1.5]}"#), None);
        assert_eq!(read_spectrum(r#"{"spectrum":["3"]}"#), None);
        assert_eq!(read_spectrum("not json"), None);
        assert_eq!(read_spectrum(r#"{"spectrum":null}"#), None);
        // 空頻譜訊息的輸出格式（鍵序與既有測試一致）。
        assert_eq!(spectrum_message(&[]), r#"{"bars":[],"type":"spectrum"}"#);
        assert_eq!(spectrum_message(&[255]), r#"{"bars":[255],"type":"spectrum"}"#);
    }

    #[test]
    fn equalizer_clamp_edges() {
        // 恰在上限的設定原樣保留。
        let edge = Equalizer { bass: 6, mid: -6, treble: 0 };
        assert_eq!(edge.clamped(), edge);
        // 超出一格與 i8 極值都收回上限。
        let over = Equalizer { bass: 7, mid: -7, treble: 127 };
        assert_eq!(over.clamped(), Equalizer { bass: 6, mid: -6, treble: 6 });
        let under = Equalizer { bass: -128, mid: 0, treble: -100 };
        assert_eq!(under.clamped(), Equalizer { bass: -6, mid: 0, treble: -6 });
        // 預設值三段皆為 0。
        assert_eq!(Equalizer::default(), Equalizer { bass: 0, mid: 0, treble: 0 });
        assert_eq!(Equalizer::MOST, 6);
    }

    #[test]
    fn head_turn_wraps_and_sound_boundaries() {
        let head = Head { x: -0.7, y: 1.4, z: 0.5, heading: 0.9, pitch: -0.02 };
        // 轉過一整圈的界線會環繞回來，其餘欄位不變。
        let turned = head.turned(0.2);
        assert!((turned.heading - 0.1).abs() < 1e-6, "{turned:?}");
        assert_eq!((turned.x, turned.y, turned.z, turned.pitch), (head.x, head.y, head.z, head.pitch));
        // 反方向轉過界線同樣環繞。
        let back = Head { heading: 0.1, ..head }.turned(-0.3);
        assert!((back.heading - 0.8).abs() < 1e-6, "{back:?}");
        // 不轉動時朝向不變。
        assert_eq!(head.turned(0.0).heading, head.heading);
        // 座標界線：絕對值須嚴格小於 10；朝向界線：絕對值可等於 1。
        assert!(!Head { x: 10.0, ..head }.is_sound());
        assert!(!Head { z: -10.0, ..head }.is_sound());
        assert!(Head { heading: 1.0, pitch: -1.0, ..head }.is_sound());
        assert!(!Head { heading: 1.01, ..head }.is_sound());
        assert!(!Head { pitch: f32::INFINITY, ..head }.is_sound());
    }

    #[test]
    fn are_sound_count_and_field_boundaries() {
        let one = make_speaker([NO_LIMIT, 100.0], 0.0, Channel::Both, [0.0, 1.0, 0.0]);
        // 空清單合法；恰好上限合法，多一隻不合法。
        assert!(are_sound(&[]));
        assert!(are_sound(&vec![one; MOST_SPEAKERS]));
        assert!(!are_sound(&vec![one; MOST_SPEAKERS + 1]));
        // 位置：絕對值須嚴格小於 16。
        assert!(are_sound(&[Speaker { at: [15.9, -15.9, 0.0], ..one }]));
        assert!(!are_sound(&[Speaker { at: [16.0, 0.0, 0.0], ..one }]));
        // 頻段：上限 24000 合法、超出不合法；上下限相等（且非無上限）不合法；
        // 上限為無上限標記時下限任意合法。
        assert!(are_sound(&[Speaker { band: [0.0, 24_000.0], ..one }]));
        assert!(!are_sound(&[Speaker { band: [0.0, 24_001.0], ..one }]));
        assert!(!are_sound(&[Speaker { band: [100.0, 100.0], ..one }]));
        assert!(are_sound(&[Speaker { band: [100.0, NO_LIMIT], ..one }]));
        assert!(!are_sound(&[Speaker { band: [-1.0, 100.0], ..one }]));
        assert!(!are_sound(&[Speaker { band: [f32::NAN, 100.0], ..one }]));
        // 音量：-40 至 12 兩端合法，超出不合法。
        assert!(are_sound(&[Speaker { level: -40.0, ..one }]));
        assert!(are_sound(&[Speaker { level: 12.0, ..one }]));
        assert!(!are_sound(&[Speaker { level: -40.1, ..one }]));
        assert!(!are_sound(&[Speaker { level: 12.1, ..one }]));
        // 延遲：0 至 50 兩端合法，超出或非數值不合法。
        assert!(are_sound(&[Speaker { delay: 50.0, ..one }]));
        assert!(!are_sound(&[Speaker { delay: 50.1, ..one }]));
        assert!(!are_sound(&[Speaker { delay: -0.1, ..one }]));
        assert!(!are_sound(&[Speaker { delay: f32::NAN, ..one }]));
    }

    #[test]
    fn empty_and_unknown_lookups() {
        // 沒有任何單元組裝不出喇叭。
        assert!(assemble(&[]).is_empty());
        // 未知車款、未知零件模型、未知客車一律查無。
        assert_eq!(in_truck("vehicle.unknown.truck"), None);
        assert_eq!(in_truck(""), None);
        assert!(!by_parts("vehicle.unknown.truck"));
        assert_eq!(of_model("/vehicle/truck/unknown/interior/model.pmd"), None);
        assert_eq!(of_model(""), None);
        assert!(coach("vehicle.unknown.coach", 2).is_none());
        assert!(!is_coach("vehicle.unknown.coach"));
        assert!(is_coach("vehicle.man.lions_24"));
    }
}
