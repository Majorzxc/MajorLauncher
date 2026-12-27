//! Сведения о моде из самого jar (раздел 5.4 ТЗ): под какой загрузчик, id,
//! название, версия, зависимости и с чем мод несовместим. Нужны, чтобы
//! проверить мод не из каталога и чтобы найти недостающие зависимости.
//!
//! Форматы: `fabric.mod.json` (Fabric), `quilt.mod.json` (Quilt),
//! `META-INF/mods.toml` (Forge, NeoForge 1.20.1), `META-INF/neoforge.mods.toml`
//! (NeoForge 1.20.2+), `mcmod.info` (старый Forge).

use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::loaders::Loader;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModLoader {
    Fabric,
    Quilt,
    Forge,
    #[serde(rename = "neoforge")]
    NeoForge,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct JarMeta {
    /// Под какие загрузчики мод (бывают сразу под несколько).
    pub loaders: Vec<ModLoader>,
    pub mods: Vec<ModEntry>,
    /// id, которые мод приносит с собой: вложенные jar и `provides`.
    pub provides: Vec<String>,
    /// Пакеты классов мода (`com.example.mod`) — по ним анализатор ошибок
    /// узнаёт мод в стеке вызовов.
    #[serde(default)]
    pub packages: Vec<String>,
    /// Описания мода для каждого загрузчика, если jar собран сразу под
    /// несколько: у каждого свои зависимости. Пусто — описание одно.
    #[serde(default)]
    pub variants: Vec<(ModLoader, Vec<ModEntry>)>,
}

impl JarMeta {
    /// Сведения глазами загрузчика сборки: Fabric читает только
    /// `fabric.mod.json`, NeoForge — только свой `mods.toml`. Иначе мод под
    /// Fabric и NeoForge сразу просил бы Fabric API в сборке NeoForge.
    pub fn for_loader(mut self, build: Loader) -> Self {
        let order: &[ModLoader] = match build {
            Loader::Vanilla => &[],
            Loader::Fabric => &[ModLoader::Fabric, ModLoader::Quilt],
            Loader::Quilt => &[ModLoader::Quilt, ModLoader::Fabric],
            Loader::Forge => &[ModLoader::Forge],
            // До 1.20.5 NeoForge читал тот же файл, что и Forge.
            Loader::NeoForge => &[ModLoader::NeoForge, ModLoader::Forge],
        };
        let own = order
            .iter()
            .find_map(|l| self.variants.iter().position(|(v, _)| v == l));
        if let Some(i) = own {
            self.mods = self.variants.swap_remove(i).1;
        }
        self.variants.clear();
        self
    }

    /// Добавить описание для ещё одного загрузчика.
    fn absorb(&mut self, part: JarMeta) {
        for l in part.loaders {
            self.loaders.push(l);
            self.variants.push((l, part.mods.clone()));
        }
        for m in part.mods {
            // Один и тот же мод описан для каждого загрузчика.
            if !self.mods.iter().any(|x| x.id == m.id) {
                self.mods.push(m);
            }
        }
        self.provides.extend(part.provides);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub depends: Vec<Dep>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DepKind {
    Required,
    /// Fabric `breaks`, Forge `incompatible`: вместе игра не запустится.
    Breaks,
    /// Fabric `conflicts`: запустится, но автор предупреждает.
    Conflicts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RangeStyle {
    /// `>=0.15 <0.17`, `^1.2`, `1.20.x` (Fabric, Quilt).
    Semver,
    /// `[47,)`, `[1.20.1,1.21)` (Forge, NeoForge).
    Maven,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dep {
    pub id: String,
    pub kind: DepKind,
    /// Подходит любой из вариантов; пусто — любая версия.
    pub ranges: Vec<String>,
    pub style: RangeStyle,
}

impl Dep {
    /// Подходит ли версия.
    pub fn accepts(&self, version: &str) -> bool {
        self.ranges.is_empty()
            || self.ranges.iter().any(|r| match self.style {
                RangeStyle::Semver => semver_ok(r, version),
                RangeStyle::Maven => maven_ok(r, version),
            })
    }
}

/// Прочитать сведения из jar. Нет сведений — пустой `JarMeta` (библиотека,
/// совсем старый мод).
pub fn read(jar: &Path) -> JarMeta {
    let Ok(file) = std::fs::File::open(jar) else {
        return JarMeta::default();
    };
    read_zip(file, 0)
}

/// Моды внутри jar загрузчика: id и версия. Fabric Loader с 0.15, Quilt и
/// NeoForge приносят MixinExtras с собой — отдельно его не ставят.
pub(crate) fn nested_mods(jar: &Path) -> Vec<(String, String)> {
    let Ok(file) = std::fs::File::open(jar) else {
        return Vec::new();
    };
    let Ok(mut zip) = zip::ZipArchive::new(file) else {
        return Vec::new();
    };
    let mut listed = Vec::new();
    if let Some(bytes) = entry(&mut zip, "fabric.mod.json") {
        listed.extend(jar_list(&bytes, &["jars"]));
    }
    if let Some(bytes) = entry(&mut zip, "quilt.mod.json") {
        listed.extend(jar_list(&bytes, &["quilt_loader", "jars"]));
    }
    let mut out = Vec::new();
    for name in nested_jars(&zip, listed) {
        if let Some(bytes) = entry(&mut zip, &name) {
            let inner = read_zip(std::io::Cursor::new(bytes), 1);
            out.extend(inner.mods.into_iter().map(|m| (m.id, m.version)));
        }
    }
    out
}

/// Вложенные jar: из обычных папок и те, что назвал сам мод (`listed`).
fn nested_jars<R: Read + std::io::Seek>(
    zip: &zip::ZipArchive<R>,
    listed: Vec<String>,
) -> Vec<String> {
    let mut nested: Vec<String> = zip
        .file_names()
        .filter(|n| {
            (n.starts_with("META-INF/jars/") || n.starts_with("META-INF/jarjar/"))
                && n.ends_with(".jar")
        })
        .map(str::to_string)
        .collect();
    for path in listed {
        let path = path.trim_start_matches('/').to_string();
        if !nested.contains(&path) {
            nested.push(path);
        }
    }
    nested
}

/// Сколько пакетов помнить у одного мода.
const MAX_PACKAGES: usize = 64;

/// Пакеты классов: первые три уровня (`com.example.mod`).
fn packages<R: Read + std::io::Seek>(zip: &zip::ZipArchive<R>) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    for name in zip.file_names() {
        if !name.ends_with(".class") || name.starts_with("META-INF/") {
            continue;
        }
        let parts: Vec<&str> = name.split('/').collect();
        if parts.len() < 3 {
            continue;
        }
        let depth = (parts.len() - 1).min(3);
        out.insert(parts[..depth].join("."));
        if out.len() >= MAX_PACKAGES {
            break;
        }
    }
    out.into_iter().collect()
}

fn entry<R: Read + std::io::Seek>(zip: &mut zip::ZipArchive<R>, name: &str) -> Option<Vec<u8>> {
    let mut e = zip.by_name(name).ok()?;
    if e.size() > 8 * 1024 * 1024 {
        return None;
    }
    let mut out = Vec::new();
    e.read_to_end(&mut out).ok()?;
    Some(out)
}

fn read_zip<R: Read + std::io::Seek>(reader: R, depth: usize) -> JarMeta {
    let Ok(mut zip) = zip::ZipArchive::new(reader) else {
        return JarMeta::default();
    };
    let mut meta = JarMeta::default();
    // Вложенные jar, которые объявил сам мод: путь может быть любым
    // (Forgix кладёт их в META-INF/forgix/multiversion/).
    let mut listed: Vec<String> = Vec::new();
    let mut part = |read: &dyn Fn(&mut JarMeta)| {
        let mut one = JarMeta::default();
        read(&mut one);
        meta.absorb(one);
    };
    if let Some(bytes) = entry(&mut zip, "fabric.mod.json") {
        part(&|m| fabric(&bytes, m));
        listed.extend(jar_list(&bytes, &["jars"]));
    }
    if let Some(bytes) = entry(&mut zip, "quilt.mod.json") {
        part(&|m| quilt(&bytes, m));
        listed.extend(jar_list(&bytes, &["quilt_loader", "jars"]));
    }
    let manifest = entry(&mut zip, "META-INF/MANIFEST.MF")
        .map(|m| String::from_utf8_lossy(&m).into_owned())
        .unwrap_or_default();
    let manifest_version = manifest
        .lines()
        .find_map(|l| l.strip_prefix("Implementation-Version:"))
        .map(|v| v.trim().to_string());
    if let Some(bytes) = entry(&mut zip, "META-INF/neoforge.mods.toml") {
        part(&|m| toml_mods(&bytes, ModLoader::NeoForge, manifest_version.as_deref(), m));
    }
    if let Some(bytes) = entry(&mut zip, "META-INF/mods.toml") {
        part(&|m| toml_mods(&bytes, ModLoader::Forge, manifest_version.as_deref(), m));
    }
    let mut wrapper = false;
    if meta.loaders.is_empty()
        && let Some(bytes) = entry(&mut zip, "mcmod.info")
    {
        mcmod(&bytes, &mut meta);
        // Обёртка: сам мод — во вложенном jar, а `mcmod.info` снаружи — только
        // название (MezzConfig для NeoForge). У Forge 1.12, для которого этот
        // файл придуман, ни такой строки, ни jarjar ещё не было.
        wrapper = manifest.contains("FMLModType:")
            || zip.by_name("META-INF/jarjar/metadata.json").is_ok();
        if wrapper {
            meta.loaders.clear();
        }
    }
    if meta.variants.len() < 2 {
        meta.variants.clear();
    }
    meta.packages = packages(&zip);
    // Вложенные jar — их моды считаются стоящими.
    if depth < 2 {
        for name in nested_jars(&zip, listed) {
            if let Some(bytes) = entry(&mut zip, &name) {
                let inner = read_zip(std::io::Cursor::new(bytes), depth + 1);
                if wrapper {
                    for l in &inner.loaders {
                        if !meta.loaders.contains(l) {
                            meta.loaders.push(*l);
                        }
                    }
                }
                meta.provides.extend(inner.mods.into_iter().map(|m| m.id));
                meta.provides.extend(inner.provides);
                // Весь код мода бывает во вложенном jar (Sodium для NeoForge).
                for p in inner.packages {
                    if meta.packages.len() < MAX_PACKAGES && !meta.packages.contains(&p) {
                        meta.packages.push(p);
                    }
                }
            }
        }
    }
    meta.loaders.dedup();
    meta
}

/// Пути вложенных jar из описания мода: `"jars": [{"file": "…"}]` у Fabric,
/// `"quilt_loader": {"jars": ["…"]}` у Quilt.
fn jar_list(bytes: &[u8], at: &[&str]) -> Vec<String> {
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
        return Vec::new();
    };
    // Описание пишет автор мода: на месте объекта бывает что угодно.
    at.iter()
        .try_fold(&v, |v, key| v.get(key))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|j| j.as_str().or_else(|| j["file"].as_str()))
        .filter(|p| p.ends_with(".jar") && !p.contains(".."))
        .map(str::to_string)
        .collect()
}

/// Значение зависимости Fabric: строка или список строк.
fn ranges(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) if s.trim() == "*" => Vec::new(),
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => {
            let list: Vec<String> = a
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect();
            if list.iter().any(|s| s.trim() == "*") {
                Vec::new()
            } else {
                list
            }
        }
        _ => Vec::new(),
    }
}

fn fabric(bytes: &[u8], meta: &mut JarMeta) {
    // Встречаются комментарии и лишние запятые — такие файлы просто пропускаем.
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
        return;
    };
    let Some(id) = v["id"].as_str() else { return };
    let mut depends = Vec::new();
    for (field, kind) in [
        ("depends", DepKind::Required),
        ("breaks", DepKind::Breaks),
        ("conflicts", DepKind::Conflicts),
    ] {
        if let Some(map) = v[field].as_object() {
            for (dep, range) in map {
                depends.push(Dep {
                    id: dep.clone(),
                    kind,
                    ranges: ranges(range),
                    style: RangeStyle::Semver,
                });
            }
        }
    }
    meta.loaders.push(ModLoader::Fabric);
    meta.mods.push(ModEntry {
        id: id.to_string(),
        name: v["name"].as_str().unwrap_or(id).to_string(),
        version: v["version"].as_str().unwrap_or_default().to_string(),
        depends,
    });
    if let Some(list) = v["provides"].as_array() {
        meta.provides
            .extend(list.iter().filter_map(|x| x.as_str().map(str::to_string)));
    }
}

/// У Quilt версия без знака — «эта или новее, совместимая» (`1.21` → `^1.21`),
/// а не «ровно эта», как у Fabric.
fn caret(range: &str) -> String {
    range
        .split_whitespace()
        .map(|t| {
            let bare = t.starts_with(|c: char| c.is_ascii_digit()) && !t.contains(['x', 'X', '*']);
            if bare { format!("^{t}") } else { t.to_string() }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Версии зависимости Quilt: строка, список («любая из») или
/// `{"any": […]}` / `{"all": […]}`. Вложенные условия не разбираем — считаем,
/// что подходит любая: ложный запрет хуже пропущенного.
fn quilt_ranges(v: &Value) -> Vec<String> {
    let v = if v["any"].is_array() { &v["any"] } else { v };
    if let Some(all) = v["all"].as_array() {
        let parts: Option<Vec<&str>> = all.iter().map(Value::as_str).collect();
        return parts.map_or_else(Vec::new, |p| vec![caret(&p.join(" "))]);
    }
    if v.as_array()
        .is_some_and(|a| a.iter().any(|x| !x.is_string()))
    {
        return Vec::new();
    }
    ranges(v).iter().map(|r| caret(r)).collect()
}

/// `group:id` → `id`: в сборке моды известны по короткому имени.
fn quilt_id(id: &str) -> &str {
    id.rsplit(':').next().unwrap_or(id)
}

fn quilt(bytes: &[u8], meta: &mut JarMeta) {
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
        return;
    };
    let q = &v["quilt_loader"];
    let Some(id) = q["id"].as_str() else { return };
    let mut depends = Vec::new();
    for (field, kind) in [("depends", DepKind::Required), ("breaks", DepKind::Breaks)] {
        for d in q[field].as_array().into_iter().flatten() {
            let (dep, optional) = match d {
                Value::String(s) => (quilt_id(s), false),
                // `unless`: не нужен, если стоит другой мод, — не настаиваем.
                obj => (
                    quilt_id(obj["id"].as_str().unwrap_or_default()),
                    obj["optional"].as_bool().unwrap_or(false) || !obj["unless"].is_null(),
                ),
            };
            if !dep.is_empty() && !optional {
                depends.push(Dep {
                    id: dep.to_string(),
                    kind,
                    ranges: quilt_ranges(&d["versions"]),
                    style: RangeStyle::Semver,
                });
            }
        }
    }
    // `"provides": ["fabric-api", {"id": "…"}]`: Quilted Fabric API так
    // заменяет Fabric API.
    for p in q["provides"].as_array().into_iter().flatten() {
        if let Some(id) = p.as_str().or_else(|| p["id"].as_str()) {
            meta.provides.push(quilt_id(id).to_string());
        }
    }
    meta.mods.push(ModEntry {
        id: id.to_string(),
        name: q["metadata"]["name"].as_str().unwrap_or(id).to_string(),
        version: q["version"].as_str().unwrap_or_default().to_string(),
        depends,
    });
    meta.loaders.push(ModLoader::Quilt);
}

fn toml_mods(bytes: &[u8], loader: ModLoader, manifest: Option<&str>, meta: &mut JarMeta) {
    let Ok(v) = toml::from_str::<toml::Value>(&String::from_utf8_lossy(bytes)) else {
        return;
    };
    let deps = v.get("dependencies");
    let mut added = false;
    for m in v
        .get("mods")
        .and_then(|m| m.as_array())
        .into_iter()
        .flatten()
    {
        let Some(id) = m.get("modId").and_then(|x| x.as_str()) else {
            continue;
        };
        let mut version = m
            .get("version")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string();
        if version.contains("${") {
            version = manifest.unwrap_or_default().to_string();
        }
        let mut depends = Vec::new();
        for d in deps
            .and_then(|d| d.get(id))
            .and_then(|d| d.as_array())
            .into_iter()
            .flatten()
        {
            let Some(dep) = d.get("modId").and_then(|x| x.as_str()) else {
                continue;
            };
            // Forge: mandatory=true/false; NeoForge: type="required"/"optional"/"incompatible".
            let kind = match d.get("type").and_then(|t| t.as_str()) {
                Some("required") => Some(DepKind::Required),
                Some("incompatible") => Some(DepKind::Breaks),
                Some(_) => None,
                None if d.get("mandatory").and_then(|m| m.as_bool()) == Some(true) => {
                    Some(DepKind::Required)
                }
                None => None,
            };
            let Some(kind) = kind else { continue };
            let range = d
                .get("versionRange")
                .and_then(|x| x.as_str())
                .unwrap_or_default();
            depends.push(Dep {
                id: dep.to_string(),
                kind,
                ranges: if range.is_empty() || range == "*" {
                    Vec::new()
                } else {
                    vec![range.to_string()]
                },
                style: RangeStyle::Maven,
            });
        }
        meta.mods.push(ModEntry {
            id: id.to_string(),
            name: m
                .get("displayName")
                .and_then(|x| x.as_str())
                .unwrap_or(id)
                .to_string(),
            version,
            depends,
        });
        added = true;
    }
    if added {
        meta.loaders.push(loader);
    }
}

fn mcmod(bytes: &[u8], meta: &mut JarMeta) {
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
        return;
    };
    let list = match &v {
        Value::Array(a) => a.clone(),
        obj => obj["modList"].as_array().cloned().unwrap_or_default(),
    };
    for m in list {
        if let Some(id) = m["modid"].as_str() {
            meta.mods.push(ModEntry {
                id: id.to_string(),
                name: m["name"].as_str().unwrap_or(id).to_string(),
                version: m["version"].as_str().unwrap_or_default().to_string(),
                depends: Vec::new(),
            });
        }
    }
    if !meta.mods.is_empty() {
        meta.loaders.push(ModLoader::Forge);
    }
}

/// Числа версии: `1.21.1` → [1, 21, 1], `0.16.10+build.3` → [0, 16, 10].
fn nums(v: &str) -> Vec<u64> {
    let core = v.split(['+', '-']).next().unwrap_or(v);
    core.split('.').map_while(|p| p.parse().ok()).collect()
}

fn cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (nums(a), nums(b));
    let len = x.len().max(y.len());
    x.resize(len, 0);
    y.resize(len, 0);
    x.cmp(&y)
}

/// Диапазон Fabric: условия через пробел (все), `*`, `1.20.x`, `^`, `~`, `>=`…
pub fn semver_ok(range: &str, version: &str) -> bool {
    use std::cmp::Ordering::*;
    range.split_whitespace().all(|cond| {
        let (op, v) = [">=", "<=", ">", "<", "=", "^", "~"]
            .iter()
            .find_map(|o| cond.strip_prefix(o).map(|rest| (*o, rest)))
            .unwrap_or(("", cond));
        if v == "*" || v.is_empty() {
            return true;
        }
        // После «+» — метаданные сборки (2.0.0+26.1.x): по правилам semver
        // на сравнение они не влияют, и «x» в них — не шаблон версии.
        let v = v.split_once('+').map_or(v, |(core, _)| core);
        if v.contains(['x', 'X', '*']) {
            let prefix: Vec<&str> = v
                .split('.')
                .take_while(|p| !matches!(*p, "x" | "X" | "*"))
                .collect();
            let have: Vec<String> = version.split('.').map(str::to_string).collect();
            return prefix
                .iter()
                .enumerate()
                .all(|(i, p)| have.get(i).is_some_and(|h| h == p));
        }
        let c = cmp(version, v);
        match op {
            ">=" => c != Less,
            "<=" => c != Greater,
            ">" => c == Greater,
            "<" => c == Less,
            "^" => {
                let n = nums(v);
                // Fabric и Quilt сравнивают только первое число, и у нуля тоже:
                // `^0.15.0` — это и 0.19 (не как в npm).
                let Some(major) = n.first() else {
                    return true;
                };
                c != Less && nums(version).first() == Some(major)
            }
            "~" => {
                let n = nums(v);
                let upper = match n.as_slice() {
                    [major, minor, ..] => format!("{major}.{}", minor + 1),
                    [major] => format!("{}", major + 1),
                    _ => return true,
                };
                c != Less && cmp(version, &upper) == Less
            }
            // Без оператора и `=` — ровно эта версия (по числам).
            _ => c == Equal,
        }
    })
}

/// Диапазон Maven: `[47,)`, `(,48)`, `[1.20.1,1.21)`, несколько через запятую
/// между скобками; голая версия — «не младше».
pub fn maven_ok(range: &str, version: &str) -> bool {
    use std::cmp::Ordering::*;
    let range = range.trim();
    if !range.starts_with(['[', '(']) {
        return cmp(version, range) != Less;
    }
    // Разбить на отдельные отрезки: «[1,2),[3,)».
    let mut parts = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (i, c) in range.char_indices() {
        match c {
            '[' | '(' => {
                if depth == 0 {
                    start = i;
                }
                depth += 1;
            }
            ']' | ')' => {
                depth -= 1;
                if depth == 0 {
                    parts.push(&range[start..=i]);
                }
            }
            _ => {}
        }
    }
    parts.iter().any(|p| {
        let inner = &p[1..p.len() - 1];
        let (lo, hi) = match inner.split_once(',') {
            Some((l, h)) => (l.trim(), h.trim()),
            None => (inner.trim(), inner.trim()),
        };
        let lo_ok = lo.is_empty()
            || match (p.starts_with('['), cmp(version, lo)) {
                (true, c) => c != Less,
                (false, c) => c == Greater,
            };
        let hi_ok = hi.is_empty()
            || match (p.ends_with(']'), cmp(version, hi)) {
                (true, c) => c != Greater,
                (false, c) => c == Less,
            };
        lo_ok && hi_ok
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn jar(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut out);
            for (name, bytes) in entries {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap();
        }
        out.into_inner()
    }

    /// Случаи из сборки автора «Фэнтези-выживание (26.1.2)», 18.10.2026.
    #[test]
    fn build_metadata_and_forgix_nested_jars() {
        // RightClickHarvest: jamlib >=2.0.0+26.1.x, стоит 2.3.1+26.1.x.
        assert!(semver_ok(">=2.0.0+26.1.x", "2.3.1+26.1.x"));
        assert!(!semver_ok(">=2.4.0+26.1.x", "2.3.1+26.1.x"));
        assert!(
            semver_ok("1.21.x", "1.21.4"),
            "шаблон до «+» работает как раньше"
        );
        assert!(!semver_ok("1.21.x", "1.20.1"));

        // Glowing Ores (Forgix): geo_mod вложен по пути из fabric.mod.json.
        let inner = jar(&[("fabric.mod.json", br#"{"id":"geo_mod","version":"1.0.3"}"#)]);
        let outer = jar(&[
            (
                "fabric.mod.json",
                br#"{"id":"glowingores","version":"1","depends":{"geo_mod":"*"},
                    "jars":[{"file":"META-INF/forgix/multiversion/GEO-v1.0.3-mc26.1.2.jar"}]}"#,
            ),
            (
                "META-INF/forgix/multiversion/GEO-v1.0.3-mc26.1.2.jar",
                &inner,
            ),
        ]);
        let meta = read_zip(std::io::Cursor::new(outer), 0);
        assert!(
            meta.provides.iter().any(|p| p == "geo_mod"),
            "{:?}",
            meta.provides
        );
    }

    /// Один jar под несколько загрузчиков: у каждого своё описание.
    #[test]
    fn each_loader_reads_its_own_description() {
        let toml = |dep: &str| {
            format!(
                "[[mods]]\nmodId=\"m\"\nversion=\"1\"\n[[dependencies.m]]\nmodId=\"{dep}\"\ntype=\"required\"\n"
            )
        };
        let nested = jar(&[("com/inner/code/A.class", b"")]);
        let read = |entries: &[(&str, &[u8])]| read_zip(std::io::Cursor::new(jar(entries)), 0);
        let deps = |m: &JarMeta, l: Loader| -> Vec<String> {
            let m = m.clone().for_loader(l);
            assert_eq!(m.mods.len(), 1);
            m.mods[0].depends.iter().map(|d| d.id.clone()).collect()
        };
        let (neo, forge) = (toml("neo-lib"), toml("forge-lib"));
        let all = read(&[
            (
                "fabric.mod.json",
                br#"{"id":"m","depends":{"fabric-api":"*"}}"#,
            ),
            ("META-INF/neoforge.mods.toml", neo.as_bytes()),
            ("META-INF/mods.toml", forge.as_bytes()),
            ("META-INF/jarjar/inner.jar", &nested),
        ]);
        assert_eq!(
            all.loaders,
            [ModLoader::Fabric, ModLoader::NeoForge, ModLoader::Forge]
        );
        assert_eq!(all.mods.len(), 1, "для списка модов — один мод");
        assert_eq!(deps(&all, Loader::Fabric), ["fabric-api"]);
        assert_eq!(deps(&all, Loader::NeoForge), ["neo-lib"]);
        assert_eq!(deps(&all, Loader::Forge), ["forge-lib"]);
        assert_eq!(
            all.packages,
            ["com.inner.code"],
            "код вложенного jar — тоже код мода"
        );

        // До 1.20.5 у NeoForge был тот же файл, что у Forge.
        let old = read(&[
            (
                "fabric.mod.json",
                br#"{"id":"m","depends":{"fabric-api":"*"}}"#,
            ),
            ("META-INF/mods.toml", forge.as_bytes()),
        ]);
        assert_eq!(deps(&old, Loader::NeoForge), ["forge-lib"]);
        // Описание одно — чужому загрузчику показываем его же.
        let only = read(&[(
            "fabric.mod.json",
            br#"{"id":"m","depends":{"fabric-api":"*"}}"#,
        )]);
        assert!(only.variants.is_empty());
        assert_eq!(deps(&only, Loader::NeoForge), ["fabric-api"]);
    }

    /// MezzConfig (замечание автора 27.12.2026): снаружи `mcmod.info` старого
    /// Forge, а сам мод для NeoForge — внутри.
    #[test]
    fn wrapper_takes_the_loader_of_what_is_inside() {
        let toml = b"[[mods]]\nmodId=\"mezz_config\"\nversion=\"0.7.6\"\n";
        let inner = jar(&[("META-INF/neoforge.mods.toml", toml)]);
        let info = br#"[{"modid":"mezz_config","name":"MezzConfig","version":"0.7.6"}]"#;
        let read = |entries: &[(&str, &[u8])]| read_zip(std::io::Cursor::new(jar(entries)), 0);
        let m = read(&[
            (
                "META-INF/MANIFEST.MF",
                b"Manifest-Version: 1.0\nFMLModType: GAMELIBRARY\n",
            ),
            ("mcmod.info", info),
            ("META-INF/jarjar/metadata.json", b"{}"),
            ("META-INF/jarjar/mezz_config.jar", &inner),
        ]);
        assert_eq!(m.loaders, [ModLoader::NeoForge]);
        assert_eq!((m.mods.len(), m.mods[0].name.as_str()), (1, "MezzConfig"));
        // Что внутри, не узнать — загрузчик неизвестен, а не «Forge».
        let m = read(&[
            ("mcmod.info", info),
            ("META-INF/jarjar/metadata.json", b"{}"),
        ]);
        assert_eq!(m.loaders, []);
        // Настоящий старый мод — по-прежнему Forge.
        let m = read(&[
            ("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\n"),
            ("mcmod.info", info),
        ]);
        assert_eq!(m.loaders, [ModLoader::Forge]);
    }

    /// Описание в духе настоящего `quilt.mod.json` Quilted Fabric API.
    #[test]
    fn reads_quilt() {
        let bytes = br#"{"schema_version":1,"quilt_loader":{
            "group":"org.quiltmc","id":"quilted_fabric_api","version":"7.7.0",
            "metadata":{"name":"Quilted Fabric API"},
            "depends":[
                {"id":"quilt_loader","versions":">=0.25.0"},
                {"id":"minecraft","versions":{"all":[">=1.20-","<1.20.2-"]}},
                "org.quiltmc:quilt_base",
                {"id":"lib","versions":"1.2"},
                {"id":"either","versions":{"any":["=1.0","=2.0"]}},
                {"id":"deep","versions":{"any":["=1.0",{"all":["=2.0"]}]}},
                {"id":"sodium","optional":true},
                {"id":"indium","unless":"canvas"}],
            "provides":["fabric",{"id":"net.fabricmc:fabric-api","version":"0.92.2"}]}}"#;
        let own = br#"{"id":"quilted_fabric_api","depends":{"fabricloader":"*"}}"#;
        let m = read_zip(
            std::io::Cursor::new(jar(&[("quilt.mod.json", bytes), ("fabric.mod.json", own)])),
            0,
        );
        assert!(m.provides.contains(&"fabric-api".to_string()));
        let ids = |l: Loader| -> Vec<String> {
            let m = m.clone().for_loader(l);
            m.mods[0].depends.iter().map(|d| d.id.clone()).collect()
        };
        assert_eq!(ids(Loader::Fabric), ["fabricloader"]);
        assert_eq!(
            ids(Loader::Quilt),
            [
                "quilt_loader",
                "minecraft",
                "quilt_base",
                "lib",
                "either",
                "deep"
            ]
        );
        let m = m.clone().for_loader(Loader::Quilt);
        let ok = |id: &str, v: &str| {
            let d = m.mods[0].depends.iter().find(|d| d.id == id).unwrap();
            d.accepts(v)
        };
        assert!(ok("quilt_loader", "0.30.2") && !ok("quilt_loader", "0.24.0"));
        assert!(ok("minecraft", "1.20.1") && !ok("minecraft", "1.20.2"));
        assert!(!ok("minecraft", "1.21.1"));
        // Версия без знака у Quilt — «эта или новее, совместимая».
        assert!(ok("lib", "1.2") && ok("lib", "1.9") && !ok("lib", "2.0"));
        assert!(ok("either", "2.0") && !ok("either", "3.0"));
        assert!(ok("deep", "9.9"), "сложное условие запретом не становится");
    }

    /// Описание не той формы — мод без сведений, а не падение лаунчера.
    #[test]
    fn odd_descriptions_are_not_a_crash() {
        let odd: &[&[u8]] = &[
            b"[]",
            b"7",
            b"\"x\"",
            b"null",
            br#"{"jars":7}"#,
            br#"{"jars":[7,{"file":[]},"a.jar"]}"#,
            br#"{"quilt_loader":"x"}"#,
            br#"{"quilt_loader":[1]}"#,
            br#"{"quilt_loader":{"id":"q","depends":["a",7,{"id":"b","versions":{}}],"jars":{}}}"#,
            br#"{"id":"f","depends":[],"breaks":7,"provides":{}}"#,
            br#"{"modList":7}"#,
        ];
        for name in ["fabric.mod.json", "quilt.mod.json", "mcmod.info"] {
            for bytes in odd {
                read_zip(std::io::Cursor::new(jar(&[(name, bytes)])), 0);
            }
        }
        let list = jar_list(
            br#"{"quilt_loader":{"jars":["a.jar"]}}"#,
            &["quilt_loader", "jars"],
        );
        assert_eq!(list, ["a.jar"]);
        let list = jar_list(br#"{"jars":[7,{"file":"b.jar"}]}"#, &["jars"]);
        assert_eq!(list, ["b.jar"]);
    }

    #[test]
    fn ranges() {
        assert!(semver_ok(">=0.15.0", "0.16.10"));
        assert!(!semver_ok(">=0.17", "0.16.10"));
        assert!(semver_ok(">=1.20 <1.21", "1.20.4"));
        assert!(!semver_ok(">=1.20 <1.21", "1.21.1"));
        assert!(semver_ok("1.21.x", "1.21.1"));
        assert!(!semver_ok("1.20.x", "1.21.1"));
        assert!(semver_ok("~1.21", "1.21.1"));
        assert!(semver_ok("^0.16.0", "0.16.10") && semver_ok("^0.16.0", "0.19.5"));
        assert!(!semver_ok("^0.16.0", "0.15.9") && !semver_ok("^0.16.0", "1.0.0"));
        assert!(semver_ok("^1.21", "1.21.1") && !semver_ok("^1.21", "26.1.2"));
        assert!(semver_ok("1.21.1", "1.21.1") && !semver_ok("1.21", "1.21.1"));
        assert!(maven_ok("[47,)", "47.4.10"));
        assert!(!maven_ok("[48,)", "47.4.10"));
        assert!(maven_ok("[1.20.1,1.21)", "1.20.1") && !maven_ok("[1.20.1,1.21)", "1.21"));
        assert!(maven_ok("(,48)", "47.4.0"));
        assert!(maven_ok("[1,2),[3,)", "3.1"));
        assert!(maven_ok("47.1", "47.4.10"));
    }

    #[test]
    fn reads_fabric_and_forge() {
        let dir = tempfile::tempdir().unwrap();
        let nested = jar(&[(
            "fabric.mod.json",
            br#"{"schemaVersion":1,"id":"fabric-api-base","version":"0.4"}"#,
        )]);
        let fabric = jar(&[
            (
                "fabric.mod.json",
                br#"{"schemaVersion":1,"id":"iris","name":"Iris","version":"1.8.12",
                    "depends":{"fabricloader":">=0.15","minecraft":["1.21","1.21.1"],"sodium":"*"},
                    "breaks":{"optifabric":"*"}}"#,
            ),
            ("META-INF/jars/base.jar", &nested),
        ]);
        let path = dir.path().join("iris.jar");
        std::fs::write(&path, fabric).unwrap();
        let m = read(&path);
        assert_eq!(m.loaders, [ModLoader::Fabric]);
        assert_eq!(m.mods[0].name, "Iris");
        assert_eq!(m.provides, ["fabric-api-base"]);
        let mc = m.mods[0]
            .depends
            .iter()
            .find(|d| d.id == "minecraft")
            .unwrap();
        assert!(mc.accepts("1.21.1") && !mc.accepts("1.20.1"));
        assert!(
            m.mods[0]
                .depends
                .iter()
                .any(|d| d.id == "optifabric" && d.kind == DepKind::Breaks)
        );

        let toml = br#"
modLoader="javafml"
loaderVersion="[47,)"
[[mods]]
modId="jei"
version="${file.jarVersion}"
displayName="Just Enough Items"
[[dependencies.jei]]
    modId="forge"
    mandatory=true
    versionRange="[47.1,)"
    side="BOTH"
[[dependencies.jei]]
    modId="minecraft"
    mandatory=true
    versionRange="[1.20.1,1.21)"
"#;
        let forge = jar(&[
            ("META-INF/mods.toml", toml),
            (
                "META-INF/MANIFEST.MF",
                b"Manifest-Version: 1.0\r\nImplementation-Version: 15.2.0\r\n",
            ),
        ]);
        let path = dir.path().join("jei.jar");
        std::fs::write(&path, forge).unwrap();
        let m = read(&path);
        assert_eq!(m.loaders, [ModLoader::Forge]);
        assert_eq!(
            (m.mods[0].name.as_str(), m.mods[0].version.as_str()),
            ("Just Enough Items", "15.2.0")
        );
        let forge_dep = m.mods[0].depends.iter().find(|d| d.id == "forge").unwrap();
        assert!(forge_dep.accepts("47.4.10") && !forge_dep.accepts("47.0.3"));

        let empty = dir.path().join("lib.jar");
        std::fs::write(&empty, jar(&[("a/B.class", b"x")])).unwrap();
        assert_eq!(read(&empty), JarMeta::default());
    }
}
