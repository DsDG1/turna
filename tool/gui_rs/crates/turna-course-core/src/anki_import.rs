//! Anki `.apkg` archive parser & Turna Section converter.
//!
//! Mirrors the retired Python editor:
//! extracts `collection.anki21` / `collection.anki2` from an `.apkg` ZIP,
//! queries decks/models/notes/cards via bundled SQLite (`rusqlite`),
//! and builds valid `Section` structs containing `ankiCard` interactions ready for `merge.rs`.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::Path;

use regex::Regex;
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Map, Value};

use crate::model::{Lesson, Section, Unit};

pub const ANKI_FIELD_SEPARATOR: char = '\x1f';

#[derive(Debug, Clone)]
pub struct AnkiNotetype {
    pub id: i64,
    pub name: String,
    pub field_names: Vec<String>,
    pub template_names: Vec<String>,
    pub is_cloze: bool,
}

#[derive(Debug, Clone)]
pub struct AnkiDeck {
    pub id: i64,
    pub name: String,
    pub parent_id: i64,
    pub card_count: usize,
}

#[derive(Debug, Clone)]
pub struct AnkiNote {
    pub id: i64,
    pub mid: i64,
    pub fields: Vec<String>,
    pub tags: String,
}

#[derive(Debug, Clone)]
pub struct AnkiCard {
    pub id: i64,
    pub nid: i64,
    pub did: i64,
    pub ord: i64,
    pub queue: i64,
    pub due: i64,
    pub ivl: i64,
    pub factor: i64,
    pub reps: i64,
    pub lapses: i64,
}

#[derive(Debug, Clone, Default)]
pub struct AnkiCollection {
    pub notetypes: BTreeMap<i64, AnkiNotetype>,
    pub decks: BTreeMap<i64, AnkiDeck>,
    pub notes: Vec<AnkiNote>,
    pub cards: Vec<AnkiCard>,
    pub media: HashMap<String, String>,
}

use std::sync::OnceLock;

/// Strip basic HTML tags and common entities from Anki card field content.
/// Mirrors `anki_import.py:_strip_html`.
pub fn strip_html(html: &str) -> String {
    if !html.bytes().any(|b| matches!(b, b'<' | b'[' | b'&')) {
        return html.trim().to_string();
    }
    static BR_RE: OnceLock<Regex> = OnceLock::new();
    static SOUND_RE: OnceLock<Regex> = OnceLock::new();
    static TAG_RE: OnceLock<Regex> = OnceLock::new();

    let mut cur: Cow<'_, str> = Cow::Borrowed(html);
    if cur.contains('<') {
        let br_re = BR_RE.get_or_init(|| Regex::new(r"(?i)<br\s*/?>").expect("valid regex"));
        if let Cow::Owned(replaced) = br_re.replace_all(&cur, "\n") {
            cur = Cow::Owned(replaced);
        }
    }
    if cur.contains('[') {
        let sound_re =
            SOUND_RE.get_or_init(|| Regex::new(r"\[sound:[^\]]+\]").expect("valid regex"));
        if let Cow::Owned(replaced) = sound_re.replace_all(&cur, "") {
            cur = Cow::Owned(replaced);
        }
    }
    if cur.contains('<') {
        let tag_re = TAG_RE.get_or_init(|| Regex::new(r"<[^>]+>").expect("valid regex"));
        if let Cow::Owned(replaced) = tag_re.replace_all(&cur, "") {
            cur = Cow::Owned(replaced);
        }
    }
    if cur.contains('&') {
        return cur
            .replace("&nbsp;", " ")
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .trim()
            .to_string();
    }
    cur.trim().to_string()
}

fn extract_anki_media_refs(
    fields: &[String],
    known_media: &std::collections::HashSet<&str>,
) -> (Vec<String>, Vec<String>) {
    static SOUND_CAP_RE: OnceLock<Regex> = OnceLock::new();
    static IMG_CAP_RE: OnceLock<Regex> = OnceLock::new();
    let sound_re =
        SOUND_CAP_RE.get_or_init(|| Regex::new(r"\[sound:([^\]]+)\]").expect("valid regex"));
    let img_re = IMG_CAP_RE.get_or_init(|| {
        Regex::new(r#"(?i)<img\b[^>]*\bsrc\s*=\s*(?:"([^"]+)"|'([^']+)'|([^\s>]+))"#)
            .expect("valid regex")
    });
    let mut audio_assets = Vec::new();
    let mut image_assets = Vec::new();
    for field in fields {
        for cap in sound_re.captures_iter(field) {
            if let Some(m) = cap.get(1) {
                let name = m.as_str().trim();
                if !name.is_empty()
                    && (known_media.is_empty() || known_media.contains(name))
                    && !audio_assets.iter().any(|a| a == name)
                {
                    audio_assets.push(name.to_string());
                }
            }
        }
        for cap in img_re.captures_iter(field) {
            let matched = cap.get(1).or(cap.get(2)).or(cap.get(3));
            if let Some(m) = matched {
                let name = m.as_str().trim();
                if !name.is_empty()
                    && (known_media.is_empty() || known_media.contains(name))
                    && !image_assets.iter().any(|img| img == name)
                {
                    image_assets.push(name.to_string());
                }
            }
        }
    }
    (audio_assets, image_assets)
}

fn short_deck_name(name: &str) -> String {
    name.rsplit("::").next().unwrap_or(name).to_string()
}

fn parse_decks_json(decks_json: &str) -> BTreeMap<i64, AnkiDeck> {
    let mut out = BTreeMap::new();
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(decks_json) else {
        return out;
    };
    for (did_str, data) in map {
        let Ok(did) = did_str.parse::<i64>() else {
            continue;
        };
        let name = data
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Deck {did}"));
        out.insert(
            did,
            AnkiDeck {
                id: did,
                name,
                parent_id: 0,
                card_count: 0,
            },
        );
    }
    // Resolve hierarchical parent_id from `Parent::Child` names when present.
    let by_name: HashMap<String, i64> = out.values().map(|d| (d.name.clone(), d.id)).collect();
    for deck in out.values_mut() {
        if let Some((parent_name, _)) = deck.name.rsplit_once("::") {
            if let Some(&pid) = by_name.get(parent_name) {
                deck.parent_id = pid;
            }
        }
    }
    out
}

fn parse_notetypes_json(models_json: &str) -> BTreeMap<i64, AnkiNotetype> {
    let mut out = BTreeMap::new();
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(models_json) else {
        return out;
    };
    for (mid_str, data) in map {
        let Ok(mid) = mid_str.parse::<i64>() else {
            continue;
        };
        let name = data
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Model {mid}"));
        let field_names = data
            .get("flds")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|f| f.get("name").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let template_names = data
            .get("tmpls")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let is_cloze = data.get("type").and_then(Value::as_i64) == Some(1);
        out.insert(
            mid,
            AnkiNotetype {
                id: mid,
                name,
                field_names,
                template_names,
                is_cloze,
            },
        );
    }
    out
}

/// Parse an `.apkg` archive into an `AnkiCollection`.
pub fn parse_apkg(apkg_path: &Path) -> Result<AnkiCollection, String> {
    let file = fs::File::open(apkg_path).map_err(|e| format!("无法打开 .apkg 文件: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("无效的 .apkg ZIP 归档: {e}"))?;

    let tmp_dir = tempfile::tempdir().map_err(|e| format!("创建临时目录失败: {e}"))?;
    let mut db_path = None;
    for candidate in ["collection.anki21", "collection.anki2"] {
        if let Ok(mut entry) = archive.by_name(candidate) {
            let out = tmp_dir.path().join(candidate);
            let mut out_file =
                fs::File::create(&out).map_err(|e| format!("写入临时库失败: {e}"))?;
            io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("解压 {candidate} 失败: {e}"))?;
            db_path = Some(out);
            break;
        }
    }

    let media_map: HashMap<String, String> = match archive.by_name("media") {
        Ok(entry) => serde_json::from_reader(entry).unwrap_or_default(),
        Err(_) => HashMap::new(),
    };

    let db_path = db_path
        .ok_or_else(|| "归档中未找到 collection.anki21 或 collection.anki2 数据库".to_string())?;

    let conn = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("打开 Anki SQLite 失败: {e}"))?;

    let mut collection = AnkiCollection {
        media: media_map,
        ..Default::default()
    };

    if let Ok((decks_json, models_json)) =
        conn.query_row("SELECT decks, models FROM col LIMIT 1", [], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
    {
        collection.decks = parse_decks_json(&decks_json);
        collection.notetypes = parse_notetypes_json(&models_json);
    }

    {
        let mut stmt = conn
            .prepare("SELECT id, mid, flds, tags FROM notes ORDER BY id")
            .map_err(|e| format!("查询 notes 失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                let flds: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
                let tags: String = row.get::<_, Option<String>>(3)?.unwrap_or_default();
                Ok(AnkiNote {
                    id: row.get(0)?,
                    mid: row.get(1)?,
                    fields: flds
                        .split(ANKI_FIELD_SEPARATOR)
                        .map(str::to_string)
                        .collect(),
                    tags: tags.trim().to_string(),
                })
            })
            .map_err(|e| format!("遍历 notes 失败: {e}"))?;
        for n in rows.flatten() {
            collection.notes.push(n);
        }
    }

    {
        let mut stmt = conn
            .prepare(
                "SELECT id, nid, did, ord, queue, due, ivl, factor, reps, lapses FROM cards ORDER BY id",
            )
            .map_err(|e| format!("查询 cards 失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(AnkiCard {
                    id: row.get(0)?,
                    nid: row.get(1)?,
                    did: row.get(2)?,
                    ord: row.get::<_, Option<i64>>(3)?.unwrap_or(0),
                    queue: row.get::<_, Option<i64>>(4)?.unwrap_or(0),
                    due: row.get::<_, Option<i64>>(5)?.unwrap_or(0),
                    ivl: row.get::<_, Option<i64>>(6)?.unwrap_or(0),
                    factor: row.get::<_, Option<i64>>(7)?.unwrap_or(2500),
                    reps: row.get::<_, Option<i64>>(8)?.unwrap_or(0),
                    lapses: row.get::<_, Option<i64>>(9)?.unwrap_or(0),
                })
            })
            .map_err(|e| format!("遍历 cards 失败: {e}"))?;
        for c in rows.flatten() {
            collection.cards.push(c);
        }
    }

    let mut deck_counts: HashMap<i64, usize> = HashMap::new();
    for card in &collection.cards {
        *deck_counts.entry(card.did).or_insert(0) += 1;
    }
    for (did, count) in deck_counts {
        if let Some(d) = collection.decks.get_mut(&did) {
            d.card_count = count;
        }
    }

    Ok(collection)
}

fn build_anki_unit(
    deck_id: i64,
    deck_name: &str,
    import_id: &str,
    cards: &[&AnkiCard],
    notes_by_id: &HashMap<i64, &AnkiNote>,
    known_media: &std::collections::HashSet<&str>,
    cards_per_lesson: usize,
) -> Option<Unit> {
    let chunk_size = cards_per_lesson.max(1);
    let mut lessons = Vec::new();
    for (chunk_idx, chunk) in cards.chunks(chunk_size).enumerate() {
        let lesson_id = format!("anki-{import_id}-l{deck_id}-{chunk_idx}");
        let mut stages = Vec::new();
        for (i, card) in chunk.iter().enumerate() {
            let Some(note) = notes_by_id.get(&card.nid) else {
                continue;
            };
            if note.fields.len() < 2 {
                continue;
            }
            let front = strip_html(&note.fields[0]);
            let back = strip_html(&note.fields[1]);
            if front.is_empty() || back.is_empty() {
                continue;
            }
            let (audio_assets, image_assets) = extract_anki_media_refs(&note.fields, known_media);
            let interaction_id = format!("anki-{import_id}-n{}-c{}", note.id, card.ord);
            stages.push(json!({
                "id": format!("{lesson_id}-s{i}"),
                "name": format!("Card {}", chunk_idx * chunk_size + i + 1),
                "items": [{
                    "runtimeType": "ankiCard",
                    "id": interaction_id,
                    "front": front,
                    "back": back,
                    "audioAssets": audio_assets,
                    "imageAssets": image_assets,
                    "sourceNoteId": note.id.to_string(),
                }]
            }));
        }
        if !stages.is_empty() {
            let mut content = Map::new();
            content.insert("stages".to_string(), Value::Array(stages));
            lessons.push(Lesson {
                id: lesson_id,
                name: format!("{deck_name} #{}", chunk_idx + 1),
                description: String::new(),
                lesson_type: Some("normal".to_string()),
                template: Some("legacy".to_string()),
                prerequisite_lesson_ids: Vec::new(),
                content,
                extra: BTreeMap::new(),
            });
        }
    }
    if lessons.is_empty() {
        return None;
    }
    Some(Unit {
        id: format!("anki-{import_id}-u{deck_id}"),
        name: deck_name.to_string(),
        description: String::new(),
        prerequisite_unit_ids: Some(Vec::new()),
        lessons,
        extra: BTreeMap::new(),
    })
}

/// Convert a parsed `AnkiCollection` into Turna `Section` structs ready for `merge.rs`.
pub fn convert_apkg_to_sections(
    collection: &AnkiCollection,
    import_id: &str,
    cards_per_lesson: usize,
) -> Vec<Section> {
    let notes_by_id: HashMap<i64, &AnkiNote> = collection.notes.iter().map(|n| (n.id, n)).collect();
    let known_media: std::collections::HashSet<&str> =
        collection.media.values().map(String::as_str).collect();
    let mut cards_by_deck: HashMap<i64, Vec<&AnkiCard>> = HashMap::new();
    for card in &collection.cards {
        cards_by_deck.entry(card.did).or_default().push(card);
    }

    let mut top_decks: Vec<&AnkiDeck> = collection
        .decks
        .values()
        .filter(|d| d.parent_id == 0 || !collection.decks.contains_key(&d.parent_id))
        .collect();
    if top_decks.is_empty() {
        top_decks = collection.decks.values().collect();
    }

    let mut children_by_parent: HashMap<i64, Vec<&AnkiDeck>> = HashMap::new();
    for d in collection.decks.values() {
        if d.parent_id != 0 && d.parent_id != d.id {
            children_by_parent.entry(d.parent_id).or_default().push(d);
        }
    }

    let mut sections = Vec::new();
    for deck in top_decks {
        if deck.id == 1 && deck.name == "Default" && !cards_by_deck.contains_key(&deck.id) {
            continue;
        }

        let mut units = Vec::new();
        if let Some(child_decks) = children_by_parent.get(&deck.id) {
            for child in child_decks {
                if let Some(cc) = cards_by_deck.get(&child.id) {
                    if let Some(u) = build_anki_unit(
                        child.id,
                        &short_deck_name(&child.name),
                        import_id,
                        cc,
                        &notes_by_id,
                        &known_media,
                        cards_per_lesson,
                    ) {
                        units.push(u);
                    }
                }
            }
        }
        if let Some(dc) = cards_by_deck.get(&deck.id) {
            if let Some(u) = build_anki_unit(
                deck.id,
                &short_deck_name(&deck.name),
                import_id,
                dc,
                &notes_by_id,
                &known_media,
                cards_per_lesson,
            ) {
                units.push(u);
            }
        }
        if units.is_empty() {
            continue;
        }
        let total_cards: usize = units
            .iter()
            .flat_map(|u| &u.lessons)
            .map(Lesson::item_count)
            .sum();
        sections.push(Section {
            id: format!("anki-{import_id}-s{}", deck.id),
            name: short_deck_name(&deck.name),
            description: format!("Imported from Anki ({total_cards} cards)"),
            level: Some("A1".to_string()),
            prerequisite_section_ids: Some(Vec::new()),
            units,
            extra: BTreeMap::new(),
        });
    }

    sections
}
