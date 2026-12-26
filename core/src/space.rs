//! «Что занимает место» (замечание автора 23.12.2026): на что ушло место в
//! папке данных, какие сборки самые большие и что можно безопасно удалить.
//!
//! Один и тот же мод лежит в библиотеке, в сборках и в снапшотах жёсткими
//! ссылками — на диске он один и считается один раз. Поэтому же «освободится»
//! честное: файл, который держит ещё кто-то, места не вернёт.
//!
//! Очистка трогает только то, что не нужно ни одной сборке или скачивается
//! снова. Миры удаляются лишь вместе со сборкой из корзины.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::builds::{Builds, Instance};
use crate::content::Folder;
use crate::error::{Error, IoContext, Result};
use crate::library::Library;
use crate::loaders::{Loader, parse_version_id, version_id};
use crate::paths::DataDir;
use crate::relocate::identity;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Миры и их копии.
    Worlds,
    /// Моды, ресурспаки и шейдеры — в сборках и в библиотеке.
    Mods,
    /// Остальное в сборках: настройки, скриншоты, логи, карты.
    Builds,
    /// Версии игры, библиотеки и звуки — общие для всех сборок.
    Game,
    Java,
    Snapshots,
    Archive,
    Trash,
    Cache,
    Other,
}

#[derive(Debug, Clone, Serialize)]
pub struct Part {
    pub kind: Kind,
    pub size: u64,
}

/// Папка внутри сборки.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inside {
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BuildSpace {
    pub id: String,
    pub name: String,
    pub quick: bool,
    /// Всё, что в ней лежит, вместе с общими модами.
    pub size: u64,
    /// Самые большие папки, по убыванию.
    pub inside: Vec<Inside>,
}

/// Что можно удалить одной кнопкой.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    /// Сборки в корзине — вместе с мирами, насовсем.
    Trash,
    /// Моды из каталога, не нужные ни одной сборке.
    Mods,
    /// Автоматические снапшоты, кроме последнего у каждой сборки.
    Snapshots,
    /// Версии игры, звуки и Java, не нужные ни одной сборке.
    Game,
    /// Картинки и файлы, которые скачаются снова.
    Cache,
}

const ALL: [What; 5] = [
    What::Trash,
    What::Mods,
    What::Snapshots,
    What::Game,
    What::Cache,
];

#[derive(Debug, Clone, Serialize)]
pub struct Cleanup {
    pub what: What,
    /// Сколько места вернётся на самом деле.
    pub size: u64,
    /// Что именно уйдёт: названия сборок, модов, версий.
    pub items: Vec<String>,
    /// Почему сейчас нельзя.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Space {
    pub total: u64,
    /// Свободно на диске.
    pub free: Option<u64>,
    pub parts: Vec<Part>,
    pub builds: Vec<BuildSpace>,
    pub cleanup: Vec<Cleanup>,
}

/// Папки, где файл может быть жёсткой ссылкой. Остальные не открываем: файлов
/// десятки тысяч, а размер виден и так.
const LINKED: [&str; 4] = ["mods", "resourcepacks", "shaderpacks", "texturepacks"];

fn linked(name: &str) -> bool {
    LINKED.iter().any(|l| l.eq_ignore_ascii_case(name))
}

/// Файлы папки со всеми вложенными. Ссылки на другие папки не обходятся.
fn each_file(dir: &Path, f: &mut dyn FnMut(&Path, u64)) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in read.flatten() {
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(entry.path()),
                Ok(_) => {
                    let size = entry.metadata().map_or(0, |m| m.len());
                    f(&entry.path(), size);
                }
                Err(_) => {}
            }
        }
    }
}

fn identity_of(path: &Path) -> Option<((u32, u64), u32)> {
    identity(&std::fs::File::open(path).ok()?)
}

/// Считает каждый файл на диске один раз.
#[derive(Default)]
struct Once {
    seen: HashSet<(u32, u64)>,
}

impl Once {
    /// Сколько места занимает папка сверх уже посчитанного.
    fn add(&mut self, dir: &Path) -> u64 {
        let mut total = 0;
        each_file(dir, &mut |path, size| {
            let again = identity_of(path).is_some_and(|(id, n)| n > 1 && !self.seen.insert(id));
            if !again {
                total += size;
            }
        });
        total
    }
}

/// Папки и файлы прямо в папке.
fn children(dir: &Path) -> Vec<(String, PathBuf, bool, u64)> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    read.flatten()
        .filter_map(|e| {
            let is_dir = e.file_type().ok()?.is_dir();
            let size = if is_dir { 0 } else { e.metadata().ok()?.len() };
            Some((
                e.file_name().to_string_lossy().into_owned(),
                e.path(),
                is_dir,
                size,
            ))
        })
        .collect()
}

/// Сколько всего и на что ушло.
pub fn usage(data: &DataDir) -> Result<Space> {
    let mut once = Once::default();
    let mut sizes: HashMap<Kind, u64> = HashMap::new();
    let mut builds = Vec::new();
    let names: HashMap<String, Instance> = Builds::new(data.clone())
        .list()?
        .into_iter()
        .map(|e| (e.instance.id.clone(), e.instance))
        .collect();

    for (id, path, is_dir, size) in children(&data.instances()) {
        if !is_dir {
            *sizes.entry(Kind::Builds).or_default() += size;
            continue;
        }
        let mut inside: HashMap<String, u64> = HashMap::new();
        let mut items = children(&path);
        // У версий до 1.6 папка игры — `.minecraft` внутри сборки.
        if let Some(i) = items.iter().position(|c| c.2 && c.0 == ".minecraft") {
            let home = items.swap_remove(i).1;
            items.extend(children(&home));
        }
        for (name, path, is_dir, size) in items {
            let (whole, new, kind) = if !is_dir {
                (size, size, Kind::Builds)
            } else if linked(&name) {
                (crate::builds::dir_size(&path), once.add(&path), Kind::Mods)
            } else {
                let size = crate::builds::dir_size(&path);
                let worlds = name == "saves" || name == "backups";
                let kind = if worlds { Kind::Worlds } else { Kind::Builds };
                (size, size, kind)
            };
            *sizes.entry(kind).or_default() += new;
            let label = if is_dir { name } else { String::new() };
            *inside.entry(label).or_default() += whole;
        }
        let mut inside: Vec<Inside> = inside
            .into_iter()
            .filter(|(_, size)| *size > 0)
            .map(|(name, size)| Inside { name, size })
            .collect();
        inside.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
        let known = names.get(&id);
        builds.push(BuildSpace {
            name: known.map_or_else(|| id.clone(), |i| i.name.clone()),
            quick: known.is_some_and(|i| i.quick),
            id,
            size: inside.iter().map(|i| i.size).sum(),
            inside,
        });
    }
    builds.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));

    // Порядок важен: общий мод — это «моды», а не снапшот и не корзина, в
    // которых он тоже лежит.
    for (name, path, is_dir, size) in children(data.root()) {
        let kind = match name.as_str() {
            "instances" | "snapshots" | "trash" => continue,
            "library" => Kind::Mods,
            "versions" | "libraries" | "assets" => Kind::Game,
            "java" => Kind::Java,
            "archive" => Kind::Archive,
            "cache" => Kind::Cache,
            _ => Kind::Other,
        };
        *sizes.entry(kind).or_default() += match kind {
            _ if !is_dir => size,
            // Клиент игры у загрузчиков — ссылка на тот же файл.
            Kind::Mods => once.add(&path),
            Kind::Game if name == "versions" => once.add(&path),
            _ => crate::builds::dir_size(&path),
        };
    }
    let snapshots = once.add(&snapshots_root(data));
    let trash = once.add(&data.trash());
    sizes.insert(Kind::Snapshots, snapshots);
    sizes.insert(Kind::Trash, trash);

    let mut parts: Vec<Part> = sizes
        .into_iter()
        .filter(|(_, size)| *size > 0)
        .map(|(kind, size)| Part { kind, size })
        .collect();
    parts.sort_by_key(|p| std::cmp::Reverse(p.size));
    Ok(Space {
        total: parts.iter().map(|p| p.size).sum(),
        free: crate::datadir::free_space(data.root()),
        parts,
        builds,
        cleanup: ALL
            .into_iter()
            .map(|what| match plan(data, what) {
                Ok(p) => Cleanup {
                    what,
                    size: freed(&p.paths),
                    items: p.items,
                    problem: None,
                },
                Err(e) => Cleanup {
                    what,
                    size: 0,
                    items: Vec::new(),
                    problem: Some(e.to_string()),
                },
            })
            .filter(|c| !c.items.is_empty() || c.problem.is_some())
            .collect(),
    })
}

fn snapshots_root(data: &DataDir) -> PathBuf {
    data.root().join("snapshots")
}

/// Сколько места вернётся, если удалить эти папки и файлы: у файла не должно
/// остаться других имён.
fn freed(paths: &[PathBuf]) -> u64 {
    let mut total = 0;
    // Файл с несколькими именами: сколько из них удаляется.
    let mut shared: HashMap<(u32, u64), (u32, u32, u64)> = HashMap::new();
    let mut count = |path: &Path, size: u64| match identity_of(path) {
        Some((id, names)) if names > 1 => {
            let e = shared.entry(id).or_insert((0, names, size));
            e.0 += 1;
        }
        _ => total += size,
    };
    for path in paths {
        match std::fs::symlink_metadata(path) {
            Ok(m) if m.is_dir() => each_file(path, &mut count),
            Ok(m) => count(path, m.len()),
            Err(_) => {}
        }
    }
    let whole = shared.values().filter(|(gone, names, _)| gone >= names);
    total + whole.map(|(_, _, size)| size).sum::<u64>()
}

/// Что удалится: пути и как это назвать игроку.
#[derive(Default)]
struct Plan {
    paths: Vec<PathBuf>,
    items: Vec<String>,
}

fn plan(data: &DataDir, what: What) -> Result<Plan> {
    match what {
        What::Trash => Ok(trash_plan(data)),
        What::Mods => mods_plan(data),
        What::Snapshots => snapshots_plan(data),
        What::Game => game_plan(data),
        What::Cache => Ok(cache_plan(data)),
    }
}

/// Удалить. Ничего другого в это время идти не должно ([`crate::busy::alone`]):
/// ставящаяся версия или мод ещё ничьи. Возвращает, сколько места вернулось.
pub fn clean(data: &DataDir, what: What) -> Result<u64> {
    let plan = plan(data, what)?;
    let size = freed(&plan.paths);
    match what {
        What::Trash => {
            let builds = Builds::new(data.clone());
            for id in plan.paths.iter().filter_map(|p| p.file_name()) {
                builds.purge(&id.to_string_lossy())?;
            }
        }
        What::Mods => {
            crate::modlib::remove_unused(data, None)?;
        }
        _ => {
            for path in &plan.paths {
                let gone = if path.is_dir() {
                    std::fs::remove_dir_all(path)
                } else {
                    std::fs::remove_file(path)
                };
                match gone {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(e).at(path);
                    }
                    _ => {}
                }
            }
        }
    }
    // Занятый файл мог остаться — тогда вернулось меньше.
    Ok(size.saturating_sub(freed(&plan.paths)))
}

fn trash_plan(data: &DataDir) -> Plan {
    let names = Builds::new(data.clone()).trash_names();
    let mut plan = Plan::default();
    for (id, path, is_dir, _) in children(&data.trash()) {
        if is_dir {
            plan.items.push(names.get(&id).cloned().unwrap_or(id));
            plan.paths.push(path);
        }
    }
    plan
}

fn mods_plan(data: &DataDir) -> Result<Plan> {
    let lib = Library::new(data);
    let mut plan = Plan::default();
    for item in crate::modlib::unused(data)? {
        plan.paths.push(lib.store_path(Folder::Mods, &item.file));
        plan.items.push(match item.source {
            Some(s) => format!("{} {}", s.title, s.version_number),
            None => item.file,
        });
    }
    Ok(plan)
}

fn snapshots_plan(data: &DataDir) -> Result<Plan> {
    let builds = Builds::new(data.clone());
    let names: HashMap<String, String> = builds
        .every()?
        .into_iter()
        .map(|i| (i.id, i.name))
        .collect();
    let mut plan = Plan::default();
    for (build, path, is_dir, _) in children(&snapshots_root(data)) {
        if !is_dir {
            continue;
        }
        let Some(name) = names.get(&build) else {
            // Сборки больше нет нигде — откатывать нечего.
            plan.items.push(format!("{build}: сборка уже удалена"));
            plan.paths.push(path);
            continue;
        };
        let old = crate::snapshots::old_automatic(data, &build)?;
        if !old.is_empty() {
            plan.items.push(format!("{name}: {}", old.len()));
            plan.paths.extend(old);
        }
    }
    Ok(plan)
}

/// В кэше есть и нужное (проверенные хеши, счётчики, переводы) — удаляются
/// только картинки и скачанные файлы сборок.
fn cache_plan(data: &DataDir) -> Plan {
    let mut plan = Plan::default();
    for (dir, name) in [
        ("thumbs", "уменьшенные картинки скриншотов"),
        ("skin-textures", "картинки скинов"),
        ("modpacks", "скачанные файлы сборок"),
    ] {
        let path = data.cache().join(dir);
        if path.is_dir() {
            plan.paths.push(path);
            plan.items.push(name.into());
        }
    }
    plan
}

/// Описание версии: что ей нужно.
#[derive(Default)]
struct Needs {
    parent: Option<String>,
    index: Option<String>,
    java: Option<String>,
}

fn needs(data: &DataDir, id: &str) -> Option<Needs> {
    let bytes = std::fs::read(data.version_json(id)).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let text = |v: &serde_json::Value| v.as_str().map(str::to_string);
    Some(Needs {
        parent: text(&v["inheritsFrom"]),
        index: text(&v["assetIndex"]["id"]),
        java: text(&v["javaVersion"]["component"]),
    })
}

/// Версии игры, индексы звуков, сами звуки и Java, которые не нужны ни одной
/// сборке — ни рабочей, ни из архива или корзины. Понадобятся — скачаются
/// снова. Библиотеки не трогаем: по описаниям не видно, какие сделал
/// установщик загрузчика.
fn game_plan(data: &DataDir) -> Result<Plan> {
    let builds = Builds::new(data.clone()).every()?;
    let versions: Vec<(String, PathBuf)> = children(&data.root().join("versions"))
        .into_iter()
        .filter(|c| c.2)
        .map(|c| (c.0, c.1))
        .collect();

    let mut keep: HashSet<String> = HashSet::new();
    for b in &builds {
        keep.insert(b.version.clone());
        if b.loader == Loader::Vanilla {
            continue;
        }
        match &b.loader_version {
            Some(v) => {
                keep.insert(version_id(b.loader, &b.version, v));
            }
            // Версия загрузчика не записана — оставляем все подходящие.
            None => keep.extend(
                versions
                    .iter()
                    .filter(|(id, _)| {
                        parse_version_id(id)
                            .is_some_and(|(l, game, _)| l == b.loader && game == b.version)
                    })
                    .map(|(id, _)| id.clone()),
            ),
        }
    }
    let mut java: HashSet<String> = HashSet::new();
    let mut indexes: HashSet<String> = HashSet::new();
    let mut queue: Vec<String> = keep.iter().cloned().collect();
    while let Some(id) = queue.pop() {
        // Описания нет — версия не скачана, и нужного ей на диске ещё нет.
        let Some(n) = needs(data, &id) else { continue };
        if let Some(parent) = n.parent {
            if keep.insert(parent.clone()) {
                queue.push(parent);
            }
        } else {
            // Очень старые версии Java не называют.
            java.insert(
                n.java
                    .unwrap_or_else(|| crate::java::DEFAULT_COMPONENT.into()),
            );
        }
        indexes.extend(n.index);
    }

    let mut plan = Plan::default();
    for (id, path) in versions {
        if !keep.contains(&id) {
            plan.paths.push(path);
            plan.items.push(match parse_version_id(&id) {
                Some((loader, game, v)) => format!("Minecraft {game} {} {v}", loader.title()),
                None => format!("Minecraft {id}"),
            });
        }
    }
    for (name, path, is_dir, _) in children(&data.root().join("java")) {
        if is_dir && name != "manifests" && !java.contains(&name) {
            plan.items.push(format!("Java «{name}»"));
            plan.paths.push(path);
            let manifest = data.java_manifest(&name);
            if manifest.exists() {
                plan.paths.push(manifest);
            }
        }
    }
    if let Some(sounds) = unused_sounds(data, &indexes) {
        if !sounds.is_empty() {
            plan.items
                .push("звуки и языки, нужные только этим версиям".into());
        }
        plan.paths.extend(sounds);
    }
    Ok(plan)
}

/// Файлы `assets/`, которых нет в индексах нужных версий. `None` — нужный
/// индекс не читается: чего он требует, неизвестно, и трогать ничего нельзя.
fn unused_sounds(data: &DataDir, keep: &HashSet<String>) -> Option<Vec<PathBuf>> {
    #[derive(Deserialize)]
    struct Index {
        objects: HashMap<String, Object>,
    }
    #[derive(Deserialize)]
    struct Object {
        hash: String,
    }
    let mut needed: HashSet<String> = HashSet::new();
    for id in keep {
        let bytes = std::fs::read(data.asset_index(id)).ok()?;
        let index: Index = serde_json::from_slice(&bytes).ok()?;
        needed.extend(index.objects.into_values().map(|o| o.hash));
    }
    let mut out = Vec::new();
    for (name, path, is_dir, _) in children(&data.assets().join("indexes")) {
        if !is_dir
            && name
                .strip_suffix(".json")
                .is_some_and(|id| !keep.contains(id))
        {
            out.push(path);
        }
    }
    for (name, path, is_dir, _) in children(&data.assets().join("virtual")) {
        if is_dir && !keep.contains(&name) {
            out.push(path);
        }
    }
    each_file(&data.assets().join("objects"), &mut |path, _| {
        let hash = path.file_name().map(|n| n.to_string_lossy());
        if hash.is_some_and(|h| !needed.contains(h.as_ref())) {
            out.push(path.to_path_buf());
        }
    });
    Some(out)
}

/// Не все сборки прочитались — судить о ненужном нельзя.
pub(crate) fn unreadable(what: &str) -> Error {
    Error::Other(format!(
        "не все сборки прочитались, поэтому неясно, что лишнее: {what}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builds::LoaderChoice;

    struct Box_ {
        _root: tempfile::TempDir,
        data: DataDir,
    }

    fn sandbox() -> Box_ {
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path().join("data"));
        Box_ { _root: root, data }
    }

    fn put(path: PathBuf, size: usize) -> PathBuf {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![b'x'; size]).unwrap();
        path
    }

    fn build(data: &DataDir, name: &str, version: &str, loader: Option<&str>) -> String {
        let choice = LoaderChoice {
            loader: loader.map_or(Loader::Vanilla, |_| Loader::Fabric),
            version: loader.map(str::to_string),
        };
        Builds::new(data.clone())
            .create(name, version, choice, None)
            .unwrap()
            .id
    }

    fn part(s: &Space, kind: Kind) -> u64 {
        s.parts
            .iter()
            .find(|p| p.kind == kind)
            .map_or(0, |p| p.size)
    }

    fn cleanup(s: &Space, what: What) -> Option<&Cleanup> {
        s.cleanup.iter().find(|c| c.what == what)
    }

    /// Мод в библиотеке, двух сборках и снапшоте — один файл на диске.
    #[test]
    fn shared_file_counts_once() {
        let b = sandbox();
        let a = build(&b.data, "A", "1.21.1", Some("0.16.10"));
        let c = build(&b.data, "C", "1.21.1", Some("0.16.10"));
        let jar = put(b.data.root().join("library/mods/m.jar"), 1000);
        for id in [&a, &c] {
            let dir = b.data.instance(id).join("mods");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::hard_link(&jar, dir.join("m.jar")).unwrap();
        }
        let snap = b.data.root().join("snapshots").join(&a).join("1/mods");
        std::fs::create_dir_all(&snap).unwrap();
        std::fs::hard_link(&jar, snap.join("m.jar")).unwrap();
        put(snap.join("old.jar"), 300);
        put(b.data.instance(&a).join("saves/Мир/level.dat"), 50);

        let s = usage(&b.data).unwrap();
        assert_eq!(part(&s, Kind::Mods), 1000);
        assert_eq!(
            part(&s, Kind::Snapshots),
            300,
            "общий мод снапшоту не засчитан"
        );
        assert_eq!(part(&s, Kind::Worlds), 50);
        assert_eq!(s.total, s.parts.iter().map(|p| p.size).sum::<u64>());
        assert_eq!(s.builds[0].id, a, "самая большая — первая");
        assert_eq!(
            s.builds[0].inside[0],
            Inside {
                name: "mods".into(),
                size: 1000
            }
        );
    }

    #[test]
    fn freed_only_without_other_names() {
        let b = sandbox();
        let one = put(b.data.root().join("a/one.jar"), 10);
        std::fs::hard_link(&one, b.data.root().join("two.jar")).unwrap();
        put(b.data.root().join("a/alone.jar"), 5);
        let a = b.data.root().join("a");
        assert_eq!(freed(std::slice::from_ref(&a)), 5);
        assert_eq!(freed(&[a, b.data.root().join("two.jar")]), 15);
    }

    fn version(data: &DataDir, id: &str, json: serde_json::Value) {
        put(data.client_jar(id), 100);
        std::fs::write(data.version_json(id), json.to_string()).unwrap();
    }

    fn index(data: &DataDir, id: &str, hashes: &[&str]) {
        let objects: serde_json::Map<_, _> = hashes
            .iter()
            .map(|h| (h.to_string(), serde_json::json!({ "hash": h, "size": 1 })))
            .collect();
        put(data.asset_index(id), 1);
        let text = serde_json::json!({ "objects": objects }).to_string();
        std::fs::write(data.asset_index(id), text).unwrap();
        for h in hashes {
            put(data.asset_object(h), 7);
        }
    }

    /// Нужное сборкам (и тем, что в архиве и корзине) остаётся.
    #[test]
    fn unused_game_files_go_needed_stay() {
        let b = sandbox();
        let d = &b.data;
        let vanilla = |index: &str, java: &str| serde_json::json!({ "assetIndex": { "id": index }, "javaVersion": { "component": java } });
        version(d, "1.21.1", vanilla("17", "java-21"));
        version(d, "1.20.1", vanilla("5", "java-17"));
        version(d, "1.8.9", vanilla("1.8", "jre-legacy"));
        version(
            d,
            "1.5.2",
            serde_json::json!({ "assetIndex": { "id": "old" } }),
        );
        for (id, game) in [
            ("fabric-loader-0.16.10-1.21.1", "1.21.1"),
            ("fabric-loader-0.15.0-1.21.1", "1.21.1"),
        ] {
            version(d, id, serde_json::json!({ "inheritsFrom": game }));
        }
        index(d, "17", &["aa11", "bb22"]);
        index(d, "5", &["bb22", "cc33"]);
        index(d, "1.8", &["dd44"]);
        index(d, "old", &["ee55"]);
        for j in ["java-21", "java-17", "jre-legacy"] {
            put(d.java_dir(j).join("bin/java.exe"), 20);
            put(d.java_manifest(j), 3);
        }
        build(d, "Рабочая", "1.21.1", Some("0.16.10"));
        let gone = build(d, "Удалённая", "1.8.9", None);
        Builds::new(d.clone()).trash(&gone).unwrap();

        let s = usage(d).unwrap();
        let c = cleanup(&s, What::Game).unwrap();
        assert!(c.items.contains(&"Minecraft 1.20.1".to_string()), "{c:?}");
        assert!(c.items.contains(&"Java «java-17»".to_string()), "{c:?}");
        assert!(!c.items.iter().any(|i| i.contains("1.21.1 Fabric 0.16.10")));

        assert_eq!(clean(d, What::Game).unwrap(), c.size);
        assert!(d.client_jar("1.21.1").exists() && d.client_jar("1.8.9").exists());
        assert!(d.client_jar("fabric-loader-0.16.10-1.21.1").exists());
        assert!(!d.version_dir("1.20.1").exists() && !d.version_dir("1.5.2").exists());
        assert!(!d.version_dir("fabric-loader-0.15.0-1.21.1").exists());
        assert!(d.java_dir("java-21").exists() && d.java_dir("jre-legacy").exists());
        assert!(!d.java_dir("java-17").exists() && !d.java_manifest("java-17").exists());
        for (hash, stays) in [
            ("aa11", true),
            ("bb22", true),
            ("cc33", false),
            ("dd44", true),
            ("ee55", false),
        ] {
            assert_eq!(d.asset_object(hash).exists(), stays, "{hash}");
        }
        assert!(
            cleanup(&usage(d).unwrap(), What::Game).is_none(),
            "больше нечего"
        );
    }

    /// Индекс нужной версии не читается — звуки не трогаем.
    #[test]
    fn broken_index_keeps_sounds() {
        let b = sandbox();
        let d = &b.data;
        version(
            d,
            "1.21.1",
            serde_json::json!({ "assetIndex": { "id": "17" } }),
        );
        index(d, "17", &["aa11"]);
        std::fs::write(d.asset_index("17"), "{").unwrap();
        build(d, "A", "1.21.1", None);
        clean(d, What::Game).unwrap();
        assert!(d.asset_object("aa11").exists());
    }

    /// Сборка не читается — неизвестно, что ей нужно: чистить нельзя.
    #[test]
    fn broken_build_blocks_cleanup() {
        let b = sandbox();
        let d = &b.data;
        version(d, "1.20.1", serde_json::json!({}));
        let id = build(d, "A", "1.21.1", None);
        for f in [".majorlauncher.json", ".majorlauncher.json.bak"] {
            let path = d.instance(&id).join(f);
            assert!(path.exists(), "{f}");
            std::fs::write(path, "{").unwrap();
        }
        assert!(clean(d, What::Game).is_err());
        assert!(d.version_dir("1.20.1").exists());
        let s = usage(d).unwrap();
        assert!(cleanup(&s, What::Game).unwrap().problem.is_some());
        assert!(s.builds.iter().any(|b| b.id == id), "место всё равно видно");
    }

    #[test]
    fn trash_and_cache_are_cleaned() {
        let b = sandbox();
        let d = &b.data;
        let id = build(d, "Старая", "1.21.1", None);
        put(d.instance(&id).join("saves/w/level.dat"), 40);
        Builds::new(d.clone()).trash(&id).unwrap();
        put(d.cache().join("thumbs/1.png"), 9);
        put(d.cache().join("ai-usage.json"), 4);

        let s = usage(d).unwrap();
        assert_eq!(cleanup(&s, What::Trash).unwrap().items, ["Старая"]);
        assert!(clean(d, What::Trash).unwrap() >= 40);
        assert_eq!(clean(d, What::Cache).unwrap(), 9);
        assert!(d.cache().join("ai-usage.json").exists(), "счётчик нужен");
        assert_eq!(std::fs::read_dir(d.trash()).unwrap().count(), 0);
    }
}
