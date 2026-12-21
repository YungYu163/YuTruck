//! 黃金比對工具（第 0 關安全網）：把一張已建地圖的輸出存成黃金檔，
//! 之後換任何一塊實現，重新建圖再比對，逐項一致才算過關。
//!
//! 只讀已建地圖資料夾，不負責建圖、不進安裝包、不改開啟邏輯。
//! 用法：
//!   golden_map snapshot <已建地圖資料夾> <golden.json> [--label <名稱>]
//!   golden_map compare  <已建地圖資料夾> <golden.json>
//!   golden_map diff     <地圖資料夾A> <地圖資料夾B>
//!   golden_map selftest
//! 退出碼：0 相同、2 有差異、3 來源不一致（無效比對）、1 錯誤。
//!
//! 黃金檔只存雜湊與少量抽樣，不存遊戲資料；`map.json` 的 `source`
//! 只存雜湊（內含路徑與 MOD 檔名，不可外流，更不可存 MOD 顯示名）。

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{json, Value};
use westplay_mapdata::routing::{Graph, Plan};

const FORMAT: u64 = 1;

// ---------- SHA-256（標準演算法，自帶實現免新增依賴） ----------

struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    total: u64,
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buffer: [0; 64],
            buffered: 0,
            total: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(data.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&data[..take]);
            self.buffered += take;
            data = &data[take..];
            if self.buffered == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffered = 0;
            }
        }
        while data.len() >= 64 {
            let (block, rest) = data.split_at(64);
            let mut fixed = [0u8; 64];
            fixed.copy_from_slice(block);
            self.compress(&fixed);
            data = rest;
        }
        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buffered = data.len();
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([block[4 * i], block[4 * i + 1], block[4 * i + 2], block[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let sum1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ (!e & g);
            let temp1 = h
                .wrapping_add(sum1)
                .wrapping_add(choose)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let sum0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = sum0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, value) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }

    fn finish(mut self) -> String {
        let bit_len = self.total.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buffered != 56 {
            self.update(&[0]);
        }
        // 長度欄直接寫入緩衝尾端，避免 update 再計入 total。
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        self.compress(&block);
        self.state.iter().map(|word| format!("{word:08x}")).collect()
    }
}

fn hash_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finish()
}

fn hash_file(path: &Path) -> Result<(u64, String), String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut chunk).map_err(|e| format!("{}: {e}", path.display()))?;
        if read == 0 {
            break;
        }
        size += read as u64;
        hasher.update(&chunk[..read]);
    }
    Ok((size, hasher.finish()))
}

// ---------- 路徑與 manifest 正規化 ----------

/// 相對路徑正規化：斜線分隔，`tiles-<時間>` 資料夾名一律改 `tiles`。
fn normalized_relative(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let mut parts: Vec<String> = Vec::new();
    for component in relative.components() {
        let name = component.as_os_str().to_string_lossy().into_owned();
        if parts.is_empty() && name.starts_with("tiles-") {
            parts.push("tiles".to_owned());
        } else {
            parts.push(name);
        }
    }
    parts.join("/")
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out)?;
        } else if path.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

/// 把 JSON 內的 `tiles-<時間>` 字串片段改寫為 `tiles`（遞迴）。
fn normalize_value(value: &mut Value) {
    match value {
        Value::String(text) => {
            if let Some(at) = text.find("tiles-") {
                let rest = &text[at + 6..];
                let digits: usize = rest.chars().take_while(|c| c.is_ascii_digit()).map(|c| c.len_utf8()).sum();
                if digits > 0 {
                    *text = format!("{}tiles{}", &text[..at], &rest[digits..]);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(normalize_value),
        Value::Object(map) => map.values_mut().for_each(normalize_value),
        _ => {}
    }
}

fn canonical(value: &Value) -> String {
    // serde_json 的 Map 預設 BTreeMap，鍵序穩定；陣列保序。
    serde_json::to_string(value).unwrap_or_default()
}

// ---------- 快照 ----------

fn snapshot(root: &Path, label: &str) -> Result<Value, String> {
    let manifest_path = root.join("map.json");
    let manifest_text =
        std::fs::read_to_string(&manifest_path).map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let mut manifest: Value =
        serde_json::from_str(&manifest_text).map_err(|e| format!("map.json: {e}"))?;
    let source = manifest.as_object_mut().and_then(|map| map.remove("source"));
    let source_sha256 = source.as_ref().map(|value| hash_bytes(canonical(value).as_bytes()));
    normalize_value(&mut manifest);
    let scale = manifest.get("scale").and_then(Value::as_f64).unwrap_or(19.0) as f32;

    let mut paths = Vec::new();
    walk(root, &mut paths)?;
    paths.sort();
    let mut files = Vec::new();
    let mut total_bytes = 0u64;
    let mut places_path: Option<PathBuf> = None;
    let mut graph_path: Option<PathBuf> = None;
    for path in &paths {
        let relative = normalized_relative(root, path);
        if relative == "map.json" {
            continue;
        }
        if relative.ends_with("/places.json") || relative == "places.json" {
            places_path = Some(path.clone());
        }
        if relative.ends_with("/route-graph.bin") || relative == "route-graph.bin" {
            graph_path = Some(path.clone());
        }
        let (size, sha256) = hash_file(path)?;
        total_bytes += size;
        files.push(json!({ "path": relative, "size": size, "sha256": sha256 }));
    }
    files.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    let files_root = hash_bytes(
        files
            .iter()
            .map(|file| format!("{} {} {}\n", file["path"].as_str().unwrap_or(""), file["size"], file["sha256"].as_str().unwrap_or("")))
            .collect::<String>()
            .as_bytes(),
    );

    // 磚塊按 zoom 分組摘要，差異定位用。
    let mut by_zoom: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for file in &files {
        let path = file["path"].as_str().unwrap_or("");
        let mut parts = path.split('/');
        if parts.next() == Some("tiles") {
            if let Some(zoom) = parts.next() {
                if zoom.chars().all(|c| c.is_ascii_digit()) && path.ends_with(".pbf") {
                    let entry = by_zoom.entry(zoom.to_owned()).or_default();
                    entry.0 += 1;
                    entry.1 += file["size"].as_u64().unwrap_or(0);
                }
            }
        }
    }
    let tiles_by_zoom: Value = by_zoom
        .iter()
        .map(|(zoom, (count, bytes))| (zoom.clone(), json!({ "count": count, "bytes": bytes })))
        .collect::<serde_json::Map<_, _>>()
        .into();

    let (places, cities) = places_summary(places_path.as_deref())?;
    let (graph, routes) = graph_summary(graph_path.as_deref(), scale, &cities)?;
    let file_count = files.len();

    Ok(json!({
        "format": FORMAT,
        "tool": "golden_map 1",
        "label": label,
        "built_from": {
            "map": manifest.get("map").cloned().unwrap_or(Value::Null),
            "language": manifest.get("language").cloned().unwrap_or(Value::Null),
            "scale": scale,
            "source_sha256": source_sha256,
            "left_out_count": manifest.get("leftOut").and_then(Value::as_array).map_or(0, |a| a.len()),
        },
        "manifest_sha256": hash_bytes(canonical(&manifest).as_bytes()),
        "manifest": manifest,
        "files": files,
        "files_root_sha256": files_root,
        "tiles_by_zoom": tiles_by_zoom,
        "places": places,
        "graph": graph,
        "routes": routes,
        "summary": {
            "files": file_count,
            "bytes": total_bytes,
        },
    }))
}

/// places.json 摘要：總數、按 kind 計數、集合雜湊（排序後）與順序雜湊。
/// 同時回傳城市抽樣清單（cityId、node、also），供路線抽樣用。
fn places_summary(path: Option<&Path>) -> Result<(Value, Vec<(String, u64, Option<u64>)>), String> {
    let Some(path) = path else {
        return Ok((json!({ "count": 0 }), Vec::new()));
    };
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let parsed: Value = serde_json::from_str(&text).map_err(|e| format!("places.json: {e}"))?;
    let entries = parsed.as_array().cloned().unwrap_or_default();
    let mut by_kind: BTreeMap<String, u64> = BTreeMap::new();
    let mut lines: Vec<String> = Vec::new();
    let mut cities: BTreeMap<String, (u64, Option<u64>)> = BTreeMap::new();
    for entry in &entries {
        let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("");
        *by_kind.entry(kind.to_owned()).or_default() += 1;
        lines.push(canonical(entry));
        if let (Some(city_id), Some(node)) = (
            entry.get("cityId").and_then(Value::as_str),
            entry.get("node").and_then(Value::as_str).and_then(|hex| u64::from_str_radix(hex, 16).ok()),
        ) {
            let also = entry
                .get("also")
                .and_then(Value::as_str)
                .and_then(|hex| u64::from_str_radix(hex, 16).ok());
            // 同一城市多個地點：kind 為 city 者優先，其餘先到先得，確定性即可。
            if kind == "city" || !cities.contains_key(city_id) {
                cities.insert(city_id.to_owned(), (node, also));
            }
        }
    }
    let order_root = hash_bytes(lines.join("\n").as_bytes());
    let mut sorted = lines.clone();
    sorted.sort();
    let set_root = hash_bytes(sorted.join("\n").as_bytes());
    let city_list: Vec<(String, u64, Option<u64>)> =
        cities.into_iter().map(|(id, (node, also))| (id, node, also)).collect();
    Ok((
        json!({
            "count": entries.len(),
            "by_kind": by_kind,
            "set_sha256": set_root,
            "order_sha256": order_root,
            "cities": city_list.len(),
        }),
        city_list,
    ))
}

/// route-graph.bin 語意摘要與路線抽樣：節點／邊正規化雜湊，
/// 城市等距抽樣配對跑 routes，記錄計畫、長度、時間與節點序列雜湊。
fn graph_summary(
    path: Option<&Path>,
    scale: f32,
    cities: &[(String, u64, Option<u64>)],
) -> Result<(Value, Value), String> {
    let Some(path) = path else {
        return Ok((json!({ "nodes": 0, "ways": 0 }), json!([])));
    };
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let graph = Graph::read(&mut &bytes[..])
        .map_err(|e| format!("route-graph.bin: {e}"))?
        .with_scale(scale);

    let mut node_lines: Vec<String> = graph
        .nodes
        .iter()
        .map(|node| format!("{} {:x} {:x}", node.uid, node.x.to_bits(), node.z.to_bits()))
        .collect();
    node_lines.sort();
    let mut way_lines: Vec<String> = graph
        .ways
        .iter()
        .map(|way| {
            let from = graph.nodes.get(way.from as usize).map_or(0, |node| node.uid);
            let to = graph.nodes.get(way.to as usize).map_or(0, |node| node.uid);
            format!(
                "{from} {to} {} {:x} {:?} {:?} {:x} {} {}",
                way.item,
                way.length.to_bits(),
                way.class,
                way.kind,
                way.minutes.to_bits(),
                way.private,
                way.invisible
            )
        })
        .collect();
    way_lines.sort();
    let mut by_kind: BTreeMap<String, u64> = BTreeMap::new();
    for way in &graph.ways {
        *by_kind.entry(format!("{:?}", way.kind)).or_default() += 1;
    }

    // 城市等距抽至多 16 個，配對相鄰、對角與反向，共約 24 對。
    let sampled: Vec<&(String, u64, Option<u64>)> = if cities.len() <= 16 {
        cities.iter().collect()
    } else {
        (0..16).map(|i| &cities[i * cities.len() / 16]).collect()
    };
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    if sampled.len() >= 2 {
        for i in 0..sampled.len() - 1 {
            pairs.push((i, i + 1));
        }
        let half = sampled.len() / 2;
        for i in 0..half {
            pairs.push((i, i + half));
        }
        for i in 0..4.min(sampled.len() - 1) {
            pairs.push((i + 1, i));
        }
    }
    let mut routes = Vec::new();
    for (from_at, to_at) in pairs {
        let (from_id, from_uid, _) = sampled[from_at];
        let (to_id, to_uid, to_also) = sampled[to_at];
        let record = (|| -> Option<Value> {
            let from = graph.node(*from_uid)?;
            let mut to = graph.node(*to_uid)?;
            if let Some(also) = to_also.and_then(|uid| graph.node(uid)) {
                to = graph.further_end(from, to, also);
            }
            let offered = graph.routes(from, to, 3);
            let plans: Vec<Value> = offered
                .iter()
                .map(|(plan, route)| {
                    let node_uids: Vec<String> = route
                        .ways
                        .iter()
                        .map(|&way| {
                            graph
                                .ways
                                .get(way as usize)
                                .and_then(|way| graph.nodes.get(way.to as usize))
                                .map_or(0, |node| node.uid)
                                .to_string()
                        })
                        .collect();
                    json!({
                        "plan": format!("{plan:?}"),
                        "length_bits": route.length.to_bits(),
                        "seconds_bits": route.seconds.to_bits(),
                        "ways": route.ways.len(),
                        "nodes_sha256": hash_bytes(node_uids.join(",").as_bytes()),
                    })
                })
                .collect();
            Some(json!({ "from": from_id, "to": to_id, "plans": plans }))
        })();
        routes.push(record.unwrap_or_else(|| json!({ "from": from_id, "to": to_id, "plans": [] })));
    }

    Ok((
        json!({
            "nodes": graph.nodes.len(),
            "ways": graph.ways.len(),
            "by_kind": by_kind,
            "nodes_sha256": hash_bytes(node_lines.join("\n").as_bytes()),
            "ways_sha256": hash_bytes(way_lines.join("\n").as_bytes()),
            "scale": scale,
        }),
        Value::Array(routes),
    ))
}

// ---------- 比對 ----------

/// 回傳差異清單（空代表相同）；來源指紋不同時回 Err 表示無效比對。
fn compare_values(now: &Value, golden: &Value) -> Result<Vec<String>, String> {
    let now_source = now.pointer("/built_from/source_sha256");
    let golden_source = golden.pointer("/built_from/source_sha256");
    if now_source != golden_source {
        return Err("來源指紋不同（存檔／MOD 組合／語言已變），這次比對無效，先確認來源再比".to_owned());
    }
    let mut differences = Vec::new();
    for field in ["manifest_sha256", "files_root_sha256", "tiles_by_zoom", "places", "graph", "routes"] {
        if now.get(field) != golden.get(field) {
            differences.push(format!("{field} 不同"));
        }
    }
    // 檔案層逐檔定位（上限 50 條）。
    let index = |value: &Value| -> BTreeMap<String, (u64, String)> {
        value
            .get("files")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(|file| {
                        Some((
                            file.get("path")?.as_str()?.to_owned(),
                            (
                                file.get("size")?.as_u64()?,
                                file.get("sha256")?.as_str()?.to_owned(),
                            ),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let (now_files, golden_files) = (index(now), index(golden));
    let mut file_differences = 0usize;
    for (path, entry) in &now_files {
        match golden_files.get(path) {
            None => {
                file_differences += 1;
                if differences.len() < 50 {
                    differences.push(format!("多出檔案 {path}"));
                }
            }
            Some(known) if known != entry => {
                file_differences += 1;
                if differences.len() < 50 {
                    differences.push(format!("檔案內容不同 {path}"));
                }
            }
            _ => {}
        }
    }
    for path in golden_files.keys() {
        if !now_files.contains_key(path) {
            file_differences += 1;
            if differences.len() < 50 {
                differences.push(format!("缺少檔案 {path}"));
            }
        }
    }
    if file_differences > 0 {
        differences.push(format!("檔案層共 {file_differences} 處不同（清單上限 50 條）"));
    }
    Ok(differences)
}

fn report(differences: &[String]) -> ExitCode {
    if differences.is_empty() {
        println!("黃金比對：完全相同，過關。");
        ExitCode::from(0)
    } else {
        println!("黃金比對：{} 處差異，停在這一關評估，不要順手更新黃金。", differences.len());
        for difference in differences {
            println!("  - {difference}");
        }
        ExitCode::from(2)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let run = |args: &[String]| -> Result<ExitCode, String> {
        match args.first().map(String::as_str) {
            Some("selftest") => {
                // SHA-256 已知向量。
                let cases = [
                    ("", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
                    ("abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
                ];
                for (input, expected) in cases {
                    if hash_bytes(input.as_bytes()) != expected {
                        return Err(format!("SHA-256 自檢失敗：{input:?}"));
                    }
                }
                // 跨區塊長度（100 萬個 a）。
                let million = vec![b'a'; 1_000_000];
                if hash_bytes(&million)
                    != "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
                {
                    return Err("SHA-256 自檢失敗：百萬 a".to_owned());
                }
                println!("golden_map 自檢通過。");
                Ok(ExitCode::from(0))
            }
            Some("snapshot") => {
                let root = args.get(1).ok_or("用法：golden_map snapshot <地圖資料夾> <golden.json> [--label 名稱]")?;
                let out = args.get(2).ok_or("用法：golden_map snapshot <地圖資料夾> <golden.json> [--label 名稱]")?;
                let label = args
                    .windows(2)
                    .find(|pair| pair[0] == "--label")
                    .map(|pair| pair[1].as_str())
                    .unwrap_or("");
                let value = snapshot(Path::new(root), label)?;
                let text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
                std::fs::write(out, text).map_err(|e| format!("{out}: {e}"))?;
                println!(
                    "黃金檔已寫入 {out}：{} 個檔案、{} 位元組，總雜湊 {}",
                    value["summary"]["files"], value["summary"]["bytes"], value["files_root_sha256"]
                );
                Ok(ExitCode::from(0))
            }
            Some("compare") => {
                let root = args.get(1).ok_or("用法：golden_map compare <地圖資料夾> <golden.json>")?;
                let golden_path = args.get(2).ok_or("用法：golden_map compare <地圖資料夾> <golden.json>")?;
                let golden_text =
                    std::fs::read_to_string(golden_path).map_err(|e| format!("{golden_path}: {e}"))?;
                let golden: Value =
                    serde_json::from_str(&golden_text).map_err(|e| format!("{golden_path}: {e}"))?;
                if golden.get("format").and_then(Value::as_u64) != Some(FORMAT) {
                    return Err("黃金檔格式版本不符".to_owned());
                }
                let now = snapshot(Path::new(root), "")?;
                match compare_values(&now, &golden) {
                    Ok(differences) => Ok(report(&differences)),
                    Err(reason) => {
                        println!("{reason}");
                        Ok(ExitCode::from(3))
                    }
                }
            }
            Some("diff") => {
                let first = args.get(1).ok_or("用法：golden_map diff <地圖資料夾A> <地圖資料夾B>")?;
                let second = args.get(2).ok_or("用法：golden_map diff <地圖資料夾A> <地圖資料夾B>")?;
                let a = snapshot(Path::new(first), "")?;
                let b = snapshot(Path::new(second), "")?;
                match compare_values(&a, &b) {
                    Ok(differences) => Ok(report(&differences)),
                    Err(reason) => {
                        println!("{reason}");
                        Ok(ExitCode::from(3))
                    }
                }
            }
            _ => Err("用法：golden_map snapshot|compare|diff|selftest …".to_owned()),
        }
    };
    match run(&args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("golden_map：{message}");
            ExitCode::from(1)
        }
    }
}

// Plan 型別只在路線記錄的 Debug 輸出用到，保留匯入以免格式漂移時無聲改變。
#[allow(dead_code)]
fn plan_name(plan: Plan) -> String {
    format!("{plan:?}")
}
