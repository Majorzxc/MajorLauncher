//! Как называются действия модов в редакторе клавиш (замечание автора
//! 23.12.2026). В `options.txt` лежит только код: `key.voicechat.push_to_talk`.
//! Название игра берёт из языковых файлов мода — `assets/<мод>/lang/` внутри
//! jar; берём оттуда же: русское, а нет его — английское.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::builds::{Builds, State};
use crate::content::{self, Folder};
use crate::error::Result;
use crate::paths::DataDir;

/// Языковой файл больше этого — не языковой файл.
const LANG_MAX: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyName {
    /// Как действие названо в игре.
    pub label: String,
    /// Название мода.
    pub owner: String,
}

/// Что нашлось в прошлый раз. Моды и действия те же — jar не перечитываются.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Cache {
    #[serde(default)]
    jars: BTreeSet<String>,
    #[serde(default)]
    asked: BTreeSet<String>,
    #[serde(default)]
    names: BTreeMap<String, KeyName>,
}

/// Названия действий `ids` (коды из `options.txt` без `key_`) по модам всех
/// рабочих сборок. Чего нет в ответе, того моды не называют или мода уже нет.
pub fn names(data: &DataDir, ids: &[String]) -> Result<BTreeMap<String, KeyName>> {
    let asked: BTreeSet<String> = ids.iter().filter(|i| !i.is_empty()).cloned().collect();
    if asked.is_empty() {
        return Ok(BTreeMap::new());
    }
    let jars = jars(data)?;
    let path = data.cache().join("key-names.json");
    let old: Cache = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let marks: BTreeSet<String> = jars.iter().map(|(mark, _)| mark.clone()).collect();
    if old.jars == marks && asked.is_subset(&old.asked) {
        return Ok(old.names);
    }

    // Русское название дороже английского: ищем, пока оно не найдётся.
    let mut found: BTreeMap<String, (bool, KeyName)> = BTreeMap::new();
    for (_, jar) in &jars {
        let missing: HashSet<&str> = asked
            .iter()
            .filter(|id| found.get(*id).is_none_or(|(russian, _)| !russian))
            .map(String::as_str)
            .collect();
        if missing.is_empty() {
            break;
        }
        let labels = labels(jar, &missing);
        if labels.is_empty() {
            continue;
        }
        let owner = owner(jar);
        for (id, (russian, label)) in labels {
            if russian || !found.contains_key(&id) {
                let owner = owner.clone();
                found.insert(id, (russian, KeyName { label, owner }));
            }
        }
    }
    let new = Cache {
        jars: marks,
        asked,
        names: found.into_iter().map(|(id, (_, n))| (id, n)).collect(),
    };
    let bytes = serde_json::to_vec(&new).expect("кэш сериализуется");
    if let Err(e) = crate::paths::write_quick(&path, &bytes) {
        tracing::warn!("кэш названий клавиш не записался: {e}");
    }
    Ok(new.names)
}

/// Моды рабочих сборок, каждый файл один раз: пометка (имя, размер) и путь.
fn jars(data: &DataDir) -> Result<Vec<(String, PathBuf)>> {
    let builds = Builds::new(data.clone());
    let mut out: BTreeMap<String, PathBuf> = BTreeMap::new();
    for b in builds.list()? {
        if b.state != State::Active {
            continue;
        }
        let Ok(dir) = builds.game_dir(&b.instance.id) else {
            continue;
        };
        for f in content::files(&dir, Folder::Mods).unwrap_or_default() {
            if !f.is_dir {
                let name = f.file.trim_end_matches(".disabled");
                out.entry(format!("{name}|{}", f.size))
                    .or_insert_with(|| dir.join(Folder::Mods.dir()).join(&f.file));
            }
        }
    }
    Ok(out.into_iter().collect())
}

fn owner(jar: &Path) -> String {
    crate::modmeta::read(jar)
        .mods
        .into_iter()
        .map(|m| m.name)
        .find(|n| !n.is_empty())
        .unwrap_or_else(|| {
            let name = jar.file_name().unwrap_or_default().to_string_lossy();
            name.trim_end_matches(".disabled")
                .trim_end_matches(".jar")
                .to_string()
        })
}

/// Язык по пути внутри jar: `Some(true)` — русский, `Some(false)` — английский.
fn language(path: &str) -> Option<bool> {
    let path = path.to_lowercase();
    let [_, _, _, file] = path.split('/').collect::<Vec<_>>()[..] else {
        return None;
    };
    if !path.starts_with("assets/") || !path.contains("/lang/") {
        return None;
    }
    match file {
        "ru_ru.json" | "ru_ru.lang" => Some(true),
        "en_us.json" | "en_us.lang" => Some(false),
        _ => None,
    }
}

/// Названия нужных действий из одного jar: русское или нет и сам текст.
fn labels(jar: &Path, wanted: &HashSet<&str>) -> BTreeMap<String, (bool, String)> {
    let mut out: BTreeMap<String, (bool, String)> = BTreeMap::new();
    let Ok(file) = std::fs::File::open(jar) else {
        return out;
    };
    let Ok(mut zip) = zip::ZipArchive::new(std::io::BufReader::new(file)) else {
        return out;
    };
    let files: Vec<(String, bool)> = zip
        .file_names()
        .filter_map(|n| Some((n.to_string(), language(n)?)))
        .collect();
    for (name, russian) in files {
        let Ok(entry) = zip.by_name(&name) else {
            continue;
        };
        let mut bytes = Vec::new();
        if entry.take(LANG_MAX).read_to_end(&mut bytes).is_err() {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim_start_matches('\u{feff}');
        let mut take = |key: &str, label: &str| {
            let label = clean(label);
            if wanted.contains(key)
                && !label.is_empty()
                && (russian || out.get(key).is_none_or(|(r, _)| !r))
            {
                out.insert(key.to_string(), (russian, label));
            }
        };
        if name.to_lowercase().ends_with(".lang") {
            for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
                take(k.trim(), v);
            }
        } else {
            each_text(text, &mut take);
        }
    }
    out
}

/// Пары «ключ — текст» из языкового файла. Игра читает его нестрого (с
/// комментариями и лишними запятыми) — для таких пары ищутся в тексте.
fn each_text(text: &str, f: &mut dyn FnMut(&str, &str)) {
    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str(text) {
        for (k, v) in &map {
            if let Some(v) = v.as_str() {
                f(k, v);
            }
        }
        return;
    }
    static PAIR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"("(?:[^"\\]|\\.)*")\s*:\s*("(?:[^"\\]|\\.)*")"#).expect("выражение")
    });
    for c in PAIR.captures_iter(text) {
        let part = |i: usize| serde_json::from_str::<String>(&c[i]).ok();
        if let (Some(k), Some(v)) = (part(1), part(2)) {
            f(&k, &v);
        }
    }
}

/// Без цветовых кодов игры (`§a`) и переносов.
fn clean(label: &str) -> String {
    let mut out = String::new();
    let mut chars = label.chars();
    while let Some(c) = chars.next() {
        match c {
            '§' => {
                chars.next();
            }
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.trim().chars().take(120).collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::builds::LoaderChoice;
    use crate::loaders::Loader;

    fn jar(path: &Path, files: &[(&str, &str)]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, body) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn names_come_from_mods() {
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path());
        let choice = LoaderChoice {
            loader: Loader::Fabric,
            version: Some("0.16.10".into()),
        };
        let b = Builds::new(data.clone())
            .create("Т", "1.21.1", choice, None)
            .unwrap();
        let mods = data.instance(&b.id).join("mods");
        jar(
            &mods.join("voice.jar"),
            &[
                (
                    "fabric.mod.json",
                    r#"{"schemaVersion":1,"id":"voicechat","version":"1","name":"Simple Voice Chat"}"#,
                ),
                (
                    "assets/voicechat/lang/en_us.json",
                    r#"{"key.push_to_talk":"Push To Talk","key.mute":"Mute","other":"x"}"#,
                ),
                (
                    "assets/voicechat/lang/ru_ru.json",
                    "\u{feff}{\"key.push_to_talk\":\"§aНажать и говорить\"}",
                ),
            ],
        );
        // Старый мод: свой формат, буквы в имени файла большие, выключен.
        jar(
            &mods.join("old.jar.disabled"),
            &[("assets/old/lang/en_US.lang", "#c\nkey.zoom=Zoom in\n")],
        );
        // Нестрогий JSON: комментарий и запятая в конце.
        jar(
            &mods.join("loose.jar"),
            &[(
                "assets/loose/lang/en_us.json",
                "{ // note\n \"gui.map\": \"Open \\\"map\\\"\",\n}",
            )],
        );
        std::fs::write(mods.join("broken.jar"), "не zip").unwrap();

        let ids: Vec<String> = [
            "key.push_to_talk",
            "key.mute",
            "key.zoom",
            "gui.map",
            "key.gone",
        ]
        .map(String::from)
        .to_vec();
        let n = names(&data, &ids).unwrap();
        let label = |id: &str| n.get(id).map(|k| k.label.as_str());
        assert_eq!(label("key.push_to_talk"), Some("Нажать и говорить"));
        assert_eq!(label("key.mute"), Some("Mute"));
        assert_eq!(label("key.zoom"), Some("Zoom in"));
        assert_eq!(label("gui.map"), Some("Open \"map\""));
        assert_eq!(label("key.gone"), None);
        assert_eq!(n["key.mute"].owner, "Simple Voice Chat");
        assert_eq!(n["key.zoom"].owner, "old", "имени в jar нет — имя файла");

        // Второй раз — из кэша; новый мод — читаем снова.
        assert_eq!(names(&data, &ids[..2]).unwrap(), n);
        jar(
            &mods.join("new.jar"),
            &[("assets/new/lang/ru_ru.json", r#"{"key.gone":"Нашлось"}"#)],
        );
        assert_eq!(names(&data, &ids).unwrap()["key.gone"].label, "Нашлось");
    }

    #[test]
    fn only_language_files() {
        assert_eq!(language("assets/a/lang/ru_ru.json"), Some(true));
        assert_eq!(language("assets/a/lang/en_US.lang"), Some(false));
        assert_eq!(language("assets/a/lang/de_de.json"), None);
        assert_eq!(language("data/a/lang/en_us.json"), None);
        assert_eq!(language("assets/a/deep/lang/en_us.json"), None);
    }
}
