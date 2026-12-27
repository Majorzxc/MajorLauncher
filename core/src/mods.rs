//! Моды в сборке (разделы 5.4 и 5.6 ТЗ): что это за мод (Modrinth по хешу
//! файла или сведения из самого jar), есть ли обновление и что с ним не так.
//!
//! Всё дорогое кэшируется по SHA-1 файла: хеш (по размеру и дате), сведения
//! из jar и проверка на вредоносный код — в `cache/mods-meta.json`, ответы
//! Modrinth — в `cache/modrinth-files.json`. Повторная проверка сборки — это
//! чтение папки и двух небольших файлов.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::builds::{Builds, Instance, now};
use crate::catalog::{self, Target};
use crate::content::{self, Folder};
use crate::download::Downloader;
use crate::error::{Error, IoContext, Result};
use crate::library::{Library, is_same};
use crate::loaders::Loader;
use crate::modmeta::{self, DepKind, JarMeta, ModLoader};
use crate::modrinth::{self, ProjectType};
use crate::paths::DataDir;
use crate::suspect::{Finding, Strength};
use crate::verify::VerifyCache;

/// Неопознанный файл спрашиваем у Modrinth снова не раньше чем через неделю.
const RECHECK: u64 = 7 * 24 * 3600;

fn release() -> String {
    "release".into()
}

/// Мод, опознанный на Modrinth.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Known {
    pub project_id: String,
    pub version_id: String,
    pub title: String,
    pub version_number: String,
    /// `release`, `beta`, `alpha`.
    #[serde(default = "release")]
    pub version_type: String,
    pub icon_url: Option<String>,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    /// Обязательные зависимости (id проектов).
    pub requires: Vec<String>,
    /// Зависимости ровно этой версии (id версий): такие моды не обновляем
    /// по отдельности — обновление сломало бы этот мод.
    #[serde(default)]
    pub requires_exact: Vec<String>,
    /// Заявленные несовместимости (id проектов).
    pub incompatible: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Update {
    pub version_id: String,
    pub version_number: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModInfo {
    /// Имя файла в папке модов (с `.disabled`, если выключен).
    pub file: String,
    /// Название для показа.
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub size: u64,
    pub sha1: String,
    pub loaders: Vec<ModLoader>,
    pub modrinth: Option<Known>,
    /// Игрок сказал «доверять этому файлу».
    pub trusted: bool,
    /// Не обновлять.
    pub pinned: bool,
    pub update: Option<Update>,
    pub malware: Option<String>,
    /// Подозрительный код (5.4), который стоит показать: у модов с Modrinth —
    /// только явные признаки, доверенным — ничего.
    pub suspect: Vec<Finding>,
}

/// Уровень: блокирует запуск, предупреждение, совет (раздел 5.6 ТЗ).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Block,
    Warn,
    Tip,
}

/// Что можно сделать с предупреждением.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    /// Выключить мод.
    Disable { file: String },
    /// Удалить файл совсем (вредоносный код).
    Delete { file: String },
    /// Больше не предупреждать про этот файл.
    Trust { sha1: String },
    /// Поставить проект из каталога (недостающая зависимость, Iris для шейдеров).
    Install { project: String, title: String },
    /// Найти в каталоге.
    Search { query: String },
    /// Открыть настройки сборки — поменять загрузчик.
    Loader,
    /// Скачать эту версию заново (файл изменён).
    Redownload { version_id: String, file: String },
    /// Выключить лишние копии мода, оставить подходящую.
    DisableExtra { disable: Vec<String> },
    /// Обновить мод.
    Update { version_id: String, file: String },
    /// Открыть настройки сборки — память для игры.
    Memory,
    /// «Оптимизировать» сборку.
    Optimize,
    /// Открыть настройки питания Windows.
    PowerSettings,
    /// Открыть страницу драйверов видеокарты.
    Driver,
    /// Включить выключенный мод (нужная зависимость лежит выключенной).
    Enable { file: String },
    /// Открыть папку копий миров сборки.
    Backups,
}

#[derive(Debug, Clone, Serialize)]
pub struct Issue {
    pub level: Level,
    pub text: String,
    /// К какому моду (файл в списке); `None` — ко всей сборке.
    pub file: Option<String>,
    pub action: Option<Action>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub mods: Vec<ModInfo>,
    pub issues: Vec<Issue>,
    /// Modrinth ответил: опознание и обновления свежие.
    pub online: bool,
}

impl Report {
    pub fn blocking(&self) -> Vec<&Issue> {
        self.issues
            .iter()
            .filter(|i| i.level == Level::Block)
            .collect()
    }
}

/// Файл мода, прочитанный с диска.
#[derive(Debug, Clone)]
pub struct Local {
    pub file: String,
    pub enabled: bool,
    pub size: u64,
    pub modified: u64,
    pub sha1: String,
    pub meta: JarMeta,
    pub malware: Option<String>,
    pub suspect: Vec<Finding>,
}

#[derive(Default, Serialize, Deserialize)]
struct MetaCache {
    /// Формат: поменялось чтение jar — сведения читаются заново.
    #[serde(default)]
    version: u32,
    #[serde(default)]
    files: HashMap<String, MetaEntry>,
}

/// 2 — вложенные jar по списку из описания мода (17.10.2026);
/// 3 — подозрительный код (18.10.2026);
/// 4 — пакеты классов для анализатора ошибок (01.11.2026);
/// 5 — описание для каждого загрузчика, пакеты вложенных jar (25.12.2026);
/// 7 — загрузчик обёртки — по тому, что внутри (27.12.2026).
const META_VERSION: u32 = 7;

fn read_meta_cache(path: &Path) -> MetaCache {
    let cache: MetaCache = read_json(path);
    if cache.version == META_VERSION {
        cache
    } else {
        MetaCache {
            version: META_VERSION,
            files: HashMap::new(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct MetaEntry {
    meta: JarMeta,
    malware: Option<String>,
    #[serde(default)]
    suspect: Vec<Finding>,
}

impl MetaEntry {
    /// Jar — чужой файл, и внутри бывает что угодно. Сбой при его разборе не
    /// должен ронять список модов всей сборки.
    fn read(path: &Path) -> Self {
        let (malware, suspect) = guarded(path, crate::suspect::inspect).unwrap_or_else(|| {
            let unchecked = Finding {
                strength: Strength::Weak,
                what: "код не удалось проверить".into(),
                at: String::new(),
            };
            (None, vec![unchecked])
        });
        Self {
            meta: guarded(path, modmeta::read).unwrap_or_default(),
            malware,
            suspect,
        }
    }
}

/// Прочитать jar так, чтобы паника внутри осталась внутри; `None` — она была.
fn guarded<T>(path: &Path, read: impl FnOnce(&Path) -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(path)))
        .inspect_err(|_| tracing::warn!("сбой при разборе {}", path.display()))
        .ok()
}

#[derive(Default, Serialize, Deserialize)]
struct IdentCache {
    /// Формат кэша: поменялся — опознаём заново.
    #[serde(default)]
    version: u32,
    #[serde(default)]
    files: HashMap<String, Ident>,
}

const IDENT_VERSION: u32 = 2;

#[derive(Clone, Serialize, Deserialize)]
struct Ident {
    known: Option<Known>,
    checked: u64,
}

fn read_json<T: Default + serde::de::DeserializeOwned>(path: &Path) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec(value).expect("кэш сериализуется");
    crate::paths::write_quick(path, &bytes)
}

fn trusted_path(data: &DataDir) -> PathBuf {
    data.root().join("trusted-mods.json")
}

fn trusted(data: &DataDir) -> HashSet<String> {
    read_json::<Vec<String>>(&trusted_path(data))
        .into_iter()
        .collect()
}

/// «Доверять этому файлу»: про него больше не предупреждать.
pub fn trust(data: &DataDir, sha1: &str) -> Result<()> {
    let mut list: Vec<String> = read_json(&trusted_path(data));
    if !list.iter().any(|s| s.eq_ignore_ascii_case(sha1)) {
        list.push(sha1.to_lowercase());
    }
    write_json(&trusted_path(data), &list)
}

/// Прочитать моды сборки с диска: хеши, сведения из jar, вредоносный код.
/// Работа с диском — вызывать вне асинхронного потока.
pub fn local(data: &DataDir, build: &str) -> Result<Vec<Local>> {
    let builds = Builds::new(data.clone());
    let game_dir = builds.game_dir(build)?;
    let loader = builds.get(build)?.loader;
    let files = content::files(&game_dir, Folder::Mods)?;
    let hashes = VerifyCache::load(data.verified());
    let meta_path = data.cache().join("mods-meta.json");
    let mut cache = read_meta_cache(&meta_path);
    let mut dirty = false;
    let mut out = Vec::new();
    for f in files.into_iter().filter(|f| !f.is_dir) {
        let path = game_dir.join(Folder::Mods.dir()).join(&f.file);
        let Ok(sha1) = hashes.sha1(&path) else {
            continue;
        };
        let entry = match cache.files.get(&sha1) {
            Some(e) => e.clone(),
            None => {
                let e = MetaEntry::read(&path);
                cache.files.insert(sha1.clone(), e.clone());
                dirty = true;
                e
            }
        };
        out.push(Local {
            file: f.file,
            enabled: f.enabled,
            size: f.size,
            modified: f.modified,
            sha1,
            meta: entry.meta.for_loader(loader),
            malware: entry.malware,
            suspect: entry.suspect,
        });
    }
    // Кэш — только для скорости: не записался — в следующий раз посчитаем снова.
    if let Err(e) = hashes.save() {
        tracing::warn!("кэш хешей не записался: {e}");
    }
    if dirty && let Err(e) = write_json(&meta_path, &cache) {
        tracing::warn!("кэш сведений о модах не записался: {e}");
    }
    Ok(out)
}

/// Сведения о jar по кэшам вкладки «Моды»: хеш (по размеру и дате), что
/// внутри jar, что о нём знает Modrinth (без сети). Для библиотеки модов.
pub(crate) struct Describer {
    hashes: VerifyCache,
    meta_path: PathBuf,
    meta: MetaCache,
    ident: IdentCache,
    dirty: bool,
}

impl Describer {
    pub(crate) fn new(data: &DataDir) -> Self {
        let meta_path = data.cache().join("mods-meta.json");
        let mut ident: IdentCache = read_json(&data.cache().join("modrinth-files.json"));
        if ident.version != IDENT_VERSION {
            ident = IdentCache::default();
        }
        Self {
            hashes: VerifyCache::load(data.verified()),
            meta: read_meta_cache(&meta_path),
            meta_path,
            ident,
            dirty: false,
        }
    }

    pub(crate) fn describe(&mut self, path: &Path) -> Option<(String, JarMeta, Option<Known>)> {
        let sha1 = self.hashes.sha1(path).ok()?;
        let meta = match self.meta.files.get(&sha1) {
            Some(e) => e.meta.clone(),
            None => {
                let e = MetaEntry::read(path);
                self.meta.files.insert(sha1.clone(), e.clone());
                self.dirty = true;
                e.meta
            }
        };
        let known = self.ident.files.get(&sha1).and_then(|i| i.known.clone());
        Some((sha1, meta, known))
    }

    pub(crate) fn save(&self) -> Result<()> {
        self.hashes.save()?;
        if self.dirty {
            write_json(&self.meta_path, &self.meta)?;
        }
        Ok(())
    }
}

/// Пересчитать хеши модов сборки мимо кэша («Проверить файлы»): порчу, при
/// которой размер и дата файла не менялись, видит только пересчёт. Следующий
/// [`report`] сравнит свежие хеши с каталогом. Работа с диском.
pub fn rehash(data: &DataDir, build: &str) -> Result<()> {
    let game_dir = Builds::new(data.clone()).game_dir(build)?;
    let hashes = VerifyCache::load(data.verified());
    for f in content::files(&game_dir, Folder::Mods)? {
        if !f.is_dir {
            hashes.sha1_full(&game_dir.join(Folder::Mods.dir()).join(&f.file))?;
        }
    }
    hashes.save()
}

/// Что Modrinth сказал о файлах: опознанные, неизвестные ему и ответил ли он.
pub struct Identified {
    pub known: HashMap<String, Known>,
    /// Modrinth проверял эти хеши и не знает их.
    pub unknown: HashSet<String>,
    pub answered: bool,
}

/// Опознать файлы на Modrinth. Без сети (`online = false`) — только кэш.
pub async fn identify(
    dl: &Downloader,
    data: &DataDir,
    hashes: &[String],
    online: bool,
) -> Identified {
    let path = data.cache().join("modrinth-files.json");
    let mut cache: IdentCache = read_json(&path);
    if cache.version != IDENT_VERSION {
        cache = IdentCache {
            version: IDENT_VERSION,
            ..Default::default()
        };
    }
    let stale: Vec<String> = hashes
        .iter()
        .filter(|h| {
            cache
                .files
                .get(*h)
                .is_none_or(|i| i.known.is_none() && now().saturating_sub(i.checked) > RECHECK)
        })
        .cloned()
        .collect();
    let mut answered = !online || stale.is_empty();
    if online
        && !stale.is_empty()
        && let Ok(found) = modrinth::by_hashes(dl, &stale).await
    {
        answered = true;
        let ids: Vec<&str> = found.values().map(|v| v.project_id.as_str()).collect();
        let briefs: HashMap<String, modrinth::Brief> = modrinth::briefs(dl, &ids)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|b| (b.id.clone(), b))
            .collect();
        for h in &stale {
            let known = found.get(h).map(|v| {
                let brief = briefs.get(&v.project_id);
                let deps = |kind| {
                    v.dependencies
                        .iter()
                        .filter(|d| d.dependency_type == kind)
                        .filter_map(|d| d.project_id.clone())
                        .collect()
                };
                Known {
                    project_id: v.project_id.clone(),
                    version_id: v.id.clone(),
                    title: brief.map_or_else(|| v.name.clone(), |b| b.title.clone()),
                    version_number: v.version_number.clone(),
                    version_type: v.version_type.clone(),
                    icon_url: brief.and_then(|b| b.icon_url.clone()),
                    game_versions: v.game_versions.clone(),
                    loaders: v.loaders.clone(),
                    requires: deps(modrinth::DependencyType::Required),
                    requires_exact: v
                        .dependencies
                        .iter()
                        .filter(|d| d.dependency_type == modrinth::DependencyType::Required)
                        .filter_map(|d| d.version_id.clone())
                        .collect(),
                    incompatible: deps(modrinth::DependencyType::Incompatible),
                }
            });
            cache.files.insert(
                h.clone(),
                Ident {
                    known,
                    checked: now(),
                },
            );
        }
        let _ = write_json(&path, &cache);
    }
    let mut known = HashMap::new();
    let mut unknown = HashSet::new();
    for h in hashes {
        match cache.files.get(h).map(|i| &i.known) {
            Some(Some(k)) => {
                known.insert(h.clone(), k.clone());
            }
            Some(None) => {
                unknown.insert(h.clone());
            }
            None => {}
        }
    }
    Identified {
        known,
        unknown,
        answered,
    }
}

/// Новые версии опознанных модов под сборку. Без сети или если Modrinth не
/// ответил — то, что он ответил в прошлый раз (`cache/modrinth-updates.json`).
pub async fn updates(
    dl: &Downloader,
    data: &DataDir,
    instance: &Instance,
    known: &HashMap<String, Known>,
    online: bool,
) -> HashMap<String, Update> {
    let hashes: Vec<String> = known.keys().cloned().collect();
    let loaders = modrinth::loader_names(instance.loader, &instance.version);
    // Обновление зависит от загрузчика и версии игры, не только от файла.
    let key = |h: &str| format!("{}|{}|{h}", loaders.join(","), instance.version);
    let path = data.cache().join("modrinth-updates.json");
    let mut cache: HashMap<String, Update> = read_json(&path);
    let cached = |cache: &HashMap<String, Update>| {
        hashes
            .iter()
            .filter_map(|h| cache.get(&key(h)).map(|u| (h.clone(), u.clone())))
            .collect()
    };
    if !online || hashes.is_empty() {
        return cached(&cache);
    }
    let Ok(found) = modrinth::updates(dl, &hashes, &loaders, &instance.version).await else {
        return cached(&cache);
    };
    let mut out = HashMap::new();
    for (h, v) in found {
        let Some(k) = known.get(&h) else { continue };
        if k.project_id != v.project_id {
            continue;
        }
        // Стоит релиз, а новейшая — бета: ищем последний релиз.
        let v = if v.version_type != "release" && k.version_type == "release" {
            let list = modrinth::versions(dl, &k.project_id, &loaders, Some(&instance.version))
                .await
                .unwrap_or_default();
            match list.into_iter().find(|x| x.version_type == "release") {
                Some(r) => r,
                None => continue,
            }
        } else {
            v
        };
        if v.id != k.version_id {
            out.insert(
                h,
                Update {
                    version_id: v.id,
                    version_number: v.version_number,
                },
            );
        }
    }
    for h in &hashes {
        match out.get(h) {
            Some(u) => cache.insert(key(h), u.clone()),
            None => cache.remove(&key(h)),
        };
    }
    let _ = write_json(&path, &cache);
    out
}

/// Полный отчёт: диск, Modrinth (если `online`), проверки.
pub async fn report(dl: &Downloader, data: &DataDir, build: &str, online: bool) -> Result<Report> {
    let instance = Builds::new(data.clone()).get(build)?;
    let local = {
        let (data, build) = (data.clone(), build.to_string());
        tokio::task::spawn_blocking(move || local(&data, &build))
            .await
            .map_err(|e| Error::Other(format!("проверка модов прервана: {e}")))??
    };
    let hashes: Vec<String> = local.iter().map(|l| l.sha1.clone()).collect();
    let ids = identify(dl, data, &hashes, online).await;
    let updates = updates(dl, data, &instance, &ids.known, online).await;
    let game_dir = Builds::new(data.clone()).game_dir(build)?;
    let shaders = !content::files(&game_dir, Folder::ShaderPacks)?.is_empty();
    let library = library_sha1(data, &game_dir);
    Ok(check(&Context {
        instance: &instance,
        local: &local,
        known: &ids.known,
        unknown: &ids.unknown,
        updates: &updates,
        trusted: &trusted(data),
        library: &library,
        fabric: instance
            .loader_version
            .as_deref()
            .filter(|_| instance.loader == Loader::Quilt)
            .and_then(|v| crate::loaders::quilt::replaces_fabric(data, v)),
        bundled: instance
            .loader_version
            .as_deref()
            .map(|v| crate::loaders::bundled(data, instance.loader, v))
            .unwrap_or_default(),
        shaders,
        online: ids.answered && online,
    }))
}

/// Моды сборки, которые лежат из библиотеки каталога: файл → (sha1 из каталога, версия).
fn library_sha1(data: &DataDir, game_dir: &Path) -> HashMap<String, (String, String)> {
    let Ok(items) = Library::new(data).list() else {
        return HashMap::new();
    };
    items
        .into_iter()
        .filter(|i| i.folder == Folder::Mods)
        .filter_map(|i| {
            let s = i.source?;
            let here = game_dir.join(Folder::Mods.dir()).join(&i.file);
            here.exists()
                .then(|| (i.file.clone(), (s.sha1, s.version_id)))
        })
        .collect()
}

/// Всё, что нужно проверкам.
pub struct Context<'a> {
    pub instance: &'a Instance,
    pub local: &'a [Local],
    pub known: &'a HashMap<String, Known>,
    /// Modrinth проверял эти хеши и не знает их.
    pub unknown: &'a HashSet<String>,
    pub updates: &'a HashMap<String, Update>,
    pub trusted: &'a HashSet<String>,
    /// Файл → (SHA-1 из каталога, версия): лежит из библиотеки.
    pub library: &'a HashMap<String, (String, String)>,
    /// Какой Fabric Loader заменяет Quilt этой сборки (если это Quilt и он
    /// уже скачан).
    pub fabric: Option<String>,
    /// Моды, которые приносит сам загрузчик, если он уже скачан: id → версия.
    pub bundled: HashMap<String, String>,
    /// В сборке есть шейдеры.
    pub shaders: bool,
    pub online: bool,
}

/// id, которые не моды: их «наличие» проверяет сам загрузчик.
const SYSTEM: &[&str] = &[
    "minecraft",
    "java",
    "fabricloader",
    "fabric-loader",
    "quilt_loader",
    "quilt_base",
    "forge",
    "neoforge",
    "fml",
    "javafml",
    "lowcodefml",
    "mcp",
];

/// MixinExtras: ставить его отдельно не нужно, он внутри загрузчика.
const MIXIN_EXTRAS: &str = "mixinextras";

/// Загрузчик ещё не скачан, и что в нём, не прочитать. Известно, что
/// MixinExtras есть в Fabric Loader с 0.15, а также в Quilt и NeoForge.
fn has_mixin_extras(inst: &Instance) -> bool {
    match inst.loader {
        Loader::Fabric => inst
            .loader_version
            .as_deref()
            .is_none_or(|v| modmeta::semver_ok(">=0.15.0", v)),
        Loader::Quilt | Loader::NeoForge => true,
        Loader::Forge | Loader::Vanilla => false,
    }
}

/// Подходит ли версия игры. Forge и NeoForge на деле не так строги, как
/// пишут авторы (Iris для 1.21.1 заявляет `[1.21,1.21.1)` и всё равно
/// грузится), поэтому для них хватает той же линейки — 1.21.x.
fn mc_ok(d: &modmeta::Dep, game: &str) -> bool {
    if d.accepts(game) {
        return true;
    }
    if d.style != modmeta::RangeStyle::Maven {
        return false;
    }
    let line =
        |v: &str| -> Vec<u64> { v.split('.').take(2).map_while(|p| p.parse().ok()).collect() };
    d.ranges.iter().any(|r| {
        let lower = r
            .trim_start_matches(['[', '('])
            .split(',')
            .next()
            .unwrap_or_default()
            .trim();
        !lower.is_empty() && line(lower) == line(game)
    })
}

/// Копия мода подходит к сборке по версии игры и загрузчику: из нескольких
/// копий одного мода оставлять надо её.
fn fits(l: &Local, known: Option<&Known>, build: Loader, game: &str) -> bool {
    let mc = l
        .meta
        .mods
        .iter()
        .flat_map(|m| &m.depends)
        .filter(|d| d.kind == DepKind::Required && d.id == "minecraft")
        .all(|d| mc_ok(d, game));
    let mc = mc
        && (!l.meta.mods.is_empty()
            || known.is_none_or(|k| k.game_versions.iter().any(|g| g == game)));
    mc && (l.meta.loaders.is_empty() || loader_ok(build, game, &l.meta.loaders))
}

/// Зависимость требует ровно эту версию или ограничивает её сверху: такой
/// мод не обновляем — новая версия выйдет за границу.
fn caps(d: &modmeta::Dep) -> bool {
    d.ranges.iter().any(|r| match d.style {
        modmeta::RangeStyle::Semver => r
            .split_whitespace()
            .any(|c| c != "*" && !c.starts_with('>')),
        modmeta::RangeStyle::Maven => {
            let r = r.trim();
            r.starts_with(['[', '(']) && !r.ends_with(",)") && !r.ends_with(",]")
        }
    })
}

/// Версия мода, по которой можно судить: не пустая и не заготовка `${version}`.
fn real_version(v: Option<&String>) -> Option<&str> {
    v.map(String::as_str)
        .filter(|v| !v.is_empty() && !v.contains("${"))
}

/// Несовместимость (`breaks`, `conflicts`) касается стоящей версии. Версию не
/// узнать (id приносит другой мод) — судим только по «любая версия».
fn hits(d: &modmeta::Dep, version: Option<&String>) -> bool {
    match real_version(version) {
        Some(v) => d.accepts(v),
        None => d.ranges.iter().all(|r| r.trim() == "*"),
    }
}

fn loader_ok(build: Loader, game: &str, mod_loaders: &[ModLoader]) -> bool {
    mod_loaders.iter().any(|l| match (build, l) {
        (Loader::Fabric, ModLoader::Fabric) => true,
        // Quilt грузит и моды Fabric; наоборот — нет.
        (Loader::Quilt, ModLoader::Quilt | ModLoader::Fabric) => true,
        (Loader::Forge, ModLoader::Forge) => true,
        (Loader::NeoForge, ModLoader::NeoForge) => true,
        (Loader::NeoForge, ModLoader::Forge) => game == "1.20.1",
        _ => false,
    })
}

fn loader_names(list: &[ModLoader]) -> String {
    list.iter()
        .map(|l| match l {
            ModLoader::Fabric => "Fabric",
            ModLoader::Quilt => "Quilt",
            ModLoader::Forge => "Forge",
            ModLoader::NeoForge => "NeoForge",
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

/// Косвенные признаки к предупреждению «не опознан»: что делает код.
fn weak_note(found: &[Finding]) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for f in found.iter().filter(|f| f.strength == Strength::Weak) {
        if !seen.contains(&f.what.as_str()) {
            seen.push(&f.what);
        }
    }
    if seen.is_empty() {
        String::new()
    } else {
        format!(" Что делает код: {}.", seen.join("; "))
    }
}

/// Проверки (раздел 5.6 ТЗ, «Моды»). Без диска и сети — легко проверять.
pub fn check(cx: &Context) -> Report {
    let inst = cx.instance;
    let game = inst.version.as_str();
    let mut issues = Vec::new();
    let mut mods = Vec::new();

    // Один мод несколькими копиями. Оставить надо подходящую к сборке (а из
    // них — новую); остальные лишние. Fabric сам грузит подходящую копию,
    // Quilt («Duplicate mod»), Forge и NeoForge на копиях останавливаются.
    let mut groups: HashMap<String, Vec<&Local>> = HashMap::new();
    for l in cx.local.iter().filter(|l| l.enabled) {
        let key = l
            .meta
            .mods
            .first()
            .map(|m| m.id.clone())
            .or_else(|| cx.known.get(&l.sha1).map(|k| k.project_id.clone()));
        if let Some(key) = key {
            groups.entry(key).or_default().push(l);
        }
    }
    let version_of = |l: &Local| {
        cx.known
            .get(&l.sha1)
            .map(|k| k.version_number.clone())
            .or_else(|| l.meta.mods.first().map(|m| m.version.clone()))
            .unwrap_or_default()
    };
    let mut copies: Vec<(&Local, Vec<&Local>)> = Vec::new();
    for list in groups.into_values().filter(|l| l.len() > 1) {
        let fit: Vec<&Local> = list
            .iter()
            .copied()
            .filter(|l| fits(l, cx.known.get(&l.sha1), inst.loader, game))
            .collect();
        let pool = if fit.is_empty() { &list } else { &fit };
        let keep = *pool
            .iter()
            .max_by(|a, b| {
                // Версии равны — оставляем файл из каталога, а не его копию.
                let from_catalog = |l: &Local| cx.library.contains_key(&l.file);
                crate::loaders::compare_versions(&version_of(a), &version_of(b))
                    .then_with(|| from_catalog(a).cmp(&from_catalog(b)))
                    .then_with(|| b.file.len().cmp(&a.file.len()))
            })
            .expect("в группе есть моды");
        let extra = list.into_iter().filter(|l| l.file != keep.file).collect();
        copies.push((keep, extra));
    }
    let spare: HashSet<&str> = copies
        .iter()
        .flat_map(|(_, extra)| extra.iter().map(|l| l.file.as_str()))
        .collect();

    let enabled: Vec<&Local> = cx
        .local
        .iter()
        .filter(|l| l.enabled && !spare.contains(l.file.as_str()))
        .collect();
    // Что стоит: id из jar (с версиями), то, что моды приносят с собой, и проекты Modrinth.
    let mut present: HashSet<String> = HashSet::new();
    let mut versions: HashMap<String, String> = HashMap::new();
    let mut projects: HashSet<String> = HashSet::new();
    // Версии, которые другой мод требует ровно такими: их не обновляем.
    let mut held: HashSet<String> = HashSet::new();
    // То же по сведениям из jar: id модов, версию которых другой мод держит.
    let mut held_ids: HashSet<String> = HashSet::new();
    for l in &enabled {
        for m in &l.meta.mods {
            present.insert(m.id.clone());
            versions.insert(m.id.clone(), m.version.clone());
            for d in &m.depends {
                if d.kind == DepKind::Required && d.id != m.id && caps(d) {
                    held_ids.insert(d.id.clone());
                }
            }
        }
        present.extend(l.meta.provides.iter().cloned());
        if let Some(k) = cx.known.get(&l.sha1) {
            projects.insert(k.project_id.clone());
            held.extend(k.requires_exact.iter().cloned());
        }
    }

    // То, что приносит загрузчик. Мод принёс то же самое с собой — загрузчик
    // возьмёт версию новее, и о ней мы не знаем: не судим.
    let from_loader: HashSet<&str> = cx
        .bundled
        .iter()
        .filter(|(id, _)| !present.contains(*id))
        .map(|(id, version)| {
            versions.insert(id.clone(), version.clone());
            id.as_str()
        })
        .collect();
    present.extend(from_loader.iter().map(|id| id.to_string()));

    if inst.loader == Loader::Vanilla && !enabled.is_empty() {
        issues.push(Issue {
            level: Level::Block,
            text:
                "У сборки нет загрузчика — моды не загрузятся. Выберите Fabric, Quilt, Forge или NeoForge."
                    .into(),
            file: None,
            action: Some(Action::Loader),
        });
    }

    for l in cx.local {
        let known = cx.known.get(&l.sha1);
        let first = l.meta.mods.first();
        let name = known
            .map(|k| k.title.clone())
            .or_else(|| first.map(|m| m.name.clone()))
            .unwrap_or_else(|| {
                l.file
                    .trim_end_matches(".disabled")
                    .trim_end_matches(".jar")
                    .to_string()
            });
        let version = known
            .map(|k| k.version_number.clone())
            .or_else(|| first.map(|m| m.version.clone()))
            .unwrap_or_default();
        let pinned = known.is_some_and(|k| inst.pinned_mods.contains(&k.project_id));
        // Версию держит другой мод (требует ровно её) — обновлять нельзя.
        let held_here = known.is_some_and(|k| held.contains(&k.version_id))
            || first.is_some_and(|m| held_ids.contains(&m.id));
        let update = cx
            .updates
            .get(&l.sha1)
            .cloned()
            .filter(|_| !held_here && !spare.contains(l.file.as_str()));
        let trusted = cx.trusted.contains(&l.sha1);
        // Подозрительный код (5.4): мод с Modrinth — только явные признаки
        // (его проверяет и сам Modrinth), доверенный — ничего.
        let suspect: Vec<Finding> = if trusted {
            Vec::new()
        } else {
            l.suspect
                .iter()
                .filter(|f| known.is_none() || f.strength == Strength::Strong)
                .cloned()
                .collect()
        };
        let file = Some(l.file.clone());
        let issue = |level, text: String, action| Issue {
            level,
            text,
            file: file.clone(),
            action,
        };

        if let Some(what) = &l.malware {
            issues.push(issue(
                Level::Block,
                format!("«{name}»: найден известный вредоносный код ({what}). Удалите файл и смените пароли, если играли с ним."),
                Some(Action::Delete { file: l.file.clone() }),
            ));
        } else if l.enabled && !spare.contains(l.file.as_str()) {
            let disable = || {
                Some(Action::Disable {
                    file: l.file.clone(),
                })
            };
            // Загрузчик.
            let mod_loaders: Vec<ModLoader> = if l.meta.loaders.is_empty() {
                known
                    .map(|k| {
                        k.loaders
                            .iter()
                            .filter_map(|x| match x.as_str() {
                                "fabric" => Some(ModLoader::Fabric),
                                "quilt" => Some(ModLoader::Quilt),
                                "forge" => Some(ModLoader::Forge),
                                "neoforge" => Some(ModLoader::NeoForge),
                                _ => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                l.meta.loaders.clone()
            };
            if inst.loader != Loader::Vanilla
                && !mod_loaders.is_empty()
                && !loader_ok(inst.loader, game, &mod_loaders)
            {
                issues.push(issue(
                    Level::Block,
                    format!(
                        "«{name}» — мод для {}, а сборка на {}.",
                        loader_names(&mod_loaders),
                        inst.loader.title()
                    ),
                    disable(),
                ));
            }
            // Зависимости и несовместимости из jar.
            for m in &l.meta.mods {
                for d in &m.depends {
                    match d.kind {
                        DepKind::Required if d.id == "minecraft" => {
                            if !mc_ok(d, game) {
                                issues.push(issue(
                                    Level::Block,
                                    format!(
                                        "«{name}» не для Minecraft {game} (нужна {}).",
                                        d.ranges.join(" или ")
                                    ),
                                    disable(),
                                ));
                            }
                        }
                        DepKind::Required
                            if matches!(
                                (inst.loader, d.id.as_str()),
                                (Loader::Fabric, "fabricloader")
                                    | (Loader::Quilt, "quilt_loader")
                                    | (Loader::Forge, "forge")
                                    | (Loader::NeoForge, "neoforge")
                            ) =>
                        {
                            if let Some(lv) = &inst.loader_version
                                && !d.accepts(lv)
                            {
                                issues.push(issue(
                                    Level::Block,
                                    format!(
                                        "«{name}» нужен {} {}, а стоит {lv}.",
                                        inst.loader.title(),
                                        d.ranges.join(" или ")
                                    ),
                                    Some(Action::Loader),
                                ));
                            }
                        }
                        // Моду Fabric на Quilt важна версия Fabric, которую Quilt заменяет.
                        DepKind::Required
                            if d.id == "fabricloader"
                                && cx.fabric.as_ref().is_some_and(|v| !d.accepts(v)) =>
                        {
                            issues.push(issue(
                                Level::Block,
                                format!(
                                    "«{name}» нужен Fabric Loader {}, а Quilt {} заменяет только {}. Выберите другую версию Quilt.",
                                    d.ranges.join(" или "),
                                    inst.loader_version.as_deref().unwrap_or_default(),
                                    cx.fabric.as_deref().unwrap_or_default(),
                                ),
                                Some(Action::Loader),
                            ));
                        }
                        DepKind::Required if SYSTEM.contains(&d.id.as_str()) => {}
                        // Своя версия у загрузчика старая — нужен загрузчик новее.
                        DepKind::Required if from_loader.contains(d.id.as_str()) => {
                            let have = versions.get(&d.id);
                            if let Some(v) = real_version(have).filter(|v| !d.accepts(v)) {
                                issues.push(issue(
                                    Level::Block,
                                    format!(
                                        "«{name}» нужен «{}» {}, а в {} {} он {v}. Выберите версию {} новее.",
                                        d.id,
                                        d.ranges.join(" или "),
                                        inst.loader.title(),
                                        inst.loader_version.as_deref().unwrap_or_default(),
                                        inst.loader.title(),
                                    ),
                                    Some(Action::Loader),
                                ));
                            }
                        }
                        DepKind::Required if d.id == MIXIN_EXTRAS && !present.contains(&d.id) => {
                            if inst.loader == Loader::Fabric && !has_mixin_extras(inst) {
                                issues.push(issue(
                                    Level::Block,
                                    format!(
                                        "«{name}» нужен MixinExtras. Он есть в Fabric Loader с версии 0.15, а стоит {}.",
                                        inst.loader_version.as_deref().unwrap_or_default(),
                                    ),
                                    Some(Action::Loader),
                                ));
                            } else if !has_mixin_extras(inst) {
                                issues.push(issue(
                                    Level::Block,
                                    format!(
                                        "Для «{name}» нужен мод «{}» — его нет в сборке.",
                                        d.id
                                    ),
                                    Some(Action::Search {
                                        query: d.id.clone(),
                                    }),
                                ));
                            }
                        }
                        // Нужный мод стоит, но не той версии.
                        DepKind::Required
                            if versions.get(&d.id).is_some_and(|v| {
                                !v.is_empty() && !v.contains("${") && !d.accepts(v)
                            }) =>
                        {
                            issues.push(issue(
                                Level::Block,
                                format!(
                                    "«{name}» нужен «{}» версии {}, а стоит {}.{}",
                                    d.id,
                                    d.ranges.join(" или "),
                                    versions[&d.id],
                                    if update.is_some() {
                                        " Новая версия этого мода, скорее всего, подходит."
                                    } else {
                                        ""
                                    }
                                ),
                                // Свежая версия мода обычно собрана под свежую
                                // зависимость (XaeroPlus под новый Xaero's World Map).
                                Some(match &update {
                                    Some(u) => Action::Update {
                                        version_id: u.version_id.clone(),
                                        file: l.file.clone(),
                                    },
                                    None => Action::Search {
                                        query: d.id.clone(),
                                    },
                                }),
                            ));
                        }
                        DepKind::Required if !present.contains(&d.id) => {
                            // Если Modrinth знает, какого проекта не хватает, — его и предложим.
                            let missing_project = known
                                .and_then(|k| k.requires.iter().find(|p| !projects.contains(*p)))
                                .cloned();
                            let action = match missing_project {
                                Some(project) => Some(Action::Install {
                                    project,
                                    title: d.id.clone(),
                                }),
                                None => Some(Action::Search {
                                    query: d.id.clone(),
                                }),
                            };
                            issues.push(issue(
                                Level::Block,
                                format!("Для «{name}» нужен мод «{}» — его нет в сборке.", d.id),
                                action,
                            ));
                        }
                        DepKind::Breaks
                            if present.contains(&d.id)
                                && first.is_none_or(|f| f.id != d.id)
                                && hits(d, versions.get(&d.id)) =>
                        {
                            issues.push(issue(
                                Level::Block,
                                format!(
                                    "«{name}» несовместим с «{}»: вместе игра не запустится.",
                                    d.id
                                ),
                                disable(),
                            ));
                        }
                        DepKind::Conflicts
                            if present.contains(&d.id) && hits(d, versions.get(&d.id)) =>
                        {
                            issues.push(issue(
                                Level::Warn,
                                format!(
                                    "Автор «{name}» предупреждает о проблемах вместе с «{}».",
                                    d.id
                                ),
                                None,
                            ));
                        }
                        _ => {}
                    }
                }
            }
            if let Some(k) = known {
                if l.meta.mods.is_empty() {
                    for p in k.requires.iter().filter(|p| !projects.contains(*p)) {
                        issues.push(issue(
                            Level::Block,
                            format!(
                                "Для «{name}» нужен ещё один мод с Modrinth — его нет в сборке."
                            ),
                            Some(Action::Install {
                                project: p.clone(),
                                title: p.clone(),
                            }),
                        ));
                    }
                }
                if let Some(p) = k.incompatible.iter().find(|p| projects.contains(*p)) {
                    let other = cx
                        .known
                        .values()
                        .find(|o| &o.project_id == p)
                        .map_or_else(|| p.clone(), |o| o.title.clone());
                    issues.push(issue(
                        Level::Block,
                        format!("«{name}» несовместим с «{other}»."),
                        disable(),
                    ));
                }
                if !k.game_versions.iter().any(|g| g == game) {
                    issues.push(issue(
                        Level::Warn,
                        format!(
                            "«{name}» на Modrinth не отмечен для {game} — может не заработать."
                        ),
                        None,
                    ));
                }
            }
            // Файл из каталога изменён.
            let changed = cx
                .library
                .get(&l.file)
                .filter(|(sha1, _)| !sha1.is_empty() && !sha1.eq_ignore_ascii_case(&l.sha1));
            if let Some((_, version_id)) = changed {
                issues.push(issue(
                    Level::Block,
                    format!("Файл «{name}» изменён или повреждён — не совпадает с каталогом."),
                    Some(Action::Redownload {
                        version_id: version_id.clone(),
                        file: l.file.clone(),
                    }),
                ));
            }
            let strong: Vec<&Finding> = suspect
                .iter()
                .filter(|f| f.strength == Strength::Strong)
                .collect();
            if !strong.is_empty() {
                let what = strong
                    .iter()
                    .map(|f| format!("{} ({})", f.what, f.at))
                    .collect::<Vec<_>>()
                    .join("; ");
                issues.push(issue(
                    Level::Warn,
                    format!(
                        "«{name}»: подозрительный код — {what}. Это не обязательно вирус, но так делают кражи паролей и загрузчики чужого кода. Если мод вам не знаком — выключите его."
                    ),
                    disable(),
                ));
            }
            if cx.unknown.contains(&l.sha1) && !trusted && changed.is_none() {
                // Две копии одного мода: по названию не понять, о каком файле речь.
                let twins = cx
                    .local
                    .iter()
                    .filter(|o| o.meta.mods.first().map(|m| &m.id) == first.map(|m| &m.id))
                    .count();
                let what = if first.is_some() && twins > 1 {
                    format!("«{name}» ({})", l.file)
                } else {
                    format!("«{name}»")
                };
                issues.push(issue(
                    Level::Warn,
                    format!(
                        "{what} не из каталога Modrinth и не опознан.{} Если файл ваш или вы ему доверяете — отметьте.",
                        weak_note(&suspect)
                    ),
                    Some(Action::Trust { sha1: l.sha1.clone() }),
                ));
            }
            if let Some(u) = &update
                && !pinned
            {
                issues.push(issue(
                    Level::Tip,
                    format!(
                        "Есть обновление «{name}»: {version} → {}.",
                        u.version_number
                    ),
                    Some(Action::Update {
                        version_id: u.version_id.clone(),
                        file: l.file.clone(),
                    }),
                ));
            }
        }

        mods.push(ModInfo {
            file: l.file.clone(),
            name,
            version,
            enabled: l.enabled,
            size: l.size,
            sha1: l.sha1.clone(),
            loaders: l.meta.loaders.clone(),
            modrinth: known.cloned(),
            trusted,
            pinned,
            update,
            malware: l.malware.clone(),
            // Что делает код — и у своих файлов, которым доверяют (без
            // предупреждений); у модов с Modrinth — только явное.
            suspect: l
                .suspect
                .iter()
                .filter(|f| known.is_none() || f.strength == Strength::Strong)
                .cloned()
                .collect(),
        });
    }

    // Один мод несколькими копиями.
    let picks_copy = inst.loader == Loader::Fabric;
    for (keep, extra) in &copies {
        let info = |l: &Local| {
            mods.iter()
                .find(|m| m.file == l.file)
                .expect("мод в списке")
        };
        let kept = info(keep);
        // Одинаковые версии различаем по именам файлов.
        let same = extra.iter().any(|l| info(l).version == kept.version);
        let label = |m: &ModInfo| match same {
            true => format!("«{}»", m.file),
            false => m.version.clone(),
        };
        let others = extra
            .iter()
            .map(|l| label(info(l)))
            .collect::<Vec<_>>()
            .join(", ");
        let count = extra.len() + 1;
        let (level, text) = if picks_copy {
            (
                Level::Warn,
                format!(
                    "«{}» стоит {count} раза. {} загрузит подходящую копию ({}), лишние ({others}) лучше выключить.",
                    kept.name,
                    inst.loader.title(),
                    label(kept)
                ),
            )
        } else {
            (
                Level::Block,
                format!(
                    "«{}» стоит {count} раза — с копиями игра не запустится. Оставьте {}, выключите {others}.",
                    kept.name,
                    label(kept)
                ),
            )
        };
        issues.push(Issue {
            level,
            text,
            file: Some(keep.file.clone()),
            action: Some(Action::DisableExtra {
                disable: extra.iter().map(|l| l.file.clone()).collect(),
            }),
        });
    }

    // Quilted Fabric API уже содержит Fabric API: вдвоём они спорят за одно имя.
    let by_id = |id: &str| {
        enabled
            .iter()
            .find(|l| l.meta.mods.iter().any(|m| m.id == id))
    };
    if inst.loader == Loader::Quilt
        && by_id("quilted_fabric_api").is_some()
        && let Some(extra) = by_id("fabric-api")
    {
        issues.push(Issue {
            level: Level::Warn,
            text: "Fabric API лишний: он уже есть внутри Quilted Fabric API. С обоими игра может не запуститься — выключите Fabric API.".into(),
            file: Some(extra.file.clone()),
            action: Some(Action::Disable {
                file: extra.file.clone(),
            }),
        });
    }

    // Шейдеры без мода шейдеров.
    let shader_mod = enabled.iter().any(|l| {
        l.meta
            .mods
            .iter()
            .any(|m| matches!(m.id.as_str(), "iris" | "oculus" | "optifine" | "optifabric"))
            || l.file.to_lowercase().contains("optifine")
    });
    if cx.shaders && !shader_mod && inst.loader != Loader::Vanilla {
        let (project, title) = if inst.loader == Loader::Forge {
            ("oculus", "Oculus")
        } else {
            ("iris", "Iris")
        };
        issues.push(Issue {
            level: Level::Warn,
            text: format!("В сборке есть шейдеры, но нет мода {title} — без него они не работают."),
            file: None,
            action: Some(Action::Install {
                project: project.into(),
                title: title.into(),
            }),
        });
    }

    issues.sort_by_key(|i| i.level);
    Report {
        mods,
        issues,
        online: cx.online,
    }
}

/// Убрать мод из сборки. Свой файл (не из библиотеки) сначала переезжает в
/// библиотеку — его можно будет вернуть; файл с вредоносным кодом удаляется
/// совсем.
pub fn remove(data: &DataDir, build: &str, file: &str) -> Result<()> {
    let game_dir = Builds::new(data.clone()).game_dir(build)?;
    let path = content::inside(&game_dir, Folder::Mods, file)?;
    let lib = Library::new(data);
    let plain = file.trim_end_matches(".disabled");
    let stored = lib.store_path(Folder::Mods, plain);
    let from_library = std::fs::metadata(&stored).is_ok_and(|m| is_same(&m, &path));
    let infected = crate::malware::scan(&path).is_some();
    if infected && from_library {
        lib.forget(Folder::Mods, plain)?;
    }
    if from_library || infected {
        std::fs::remove_file(&path).at(&path)
    } else {
        lib.adopt(Folder::Mods, &path).map(|_| ())
    }
}

/// Выполнить простое действие (выключить, удалить, доверять, оставить новую).
/// Установка и обновление идут через каталог.
pub fn apply(data: &DataDir, build: &str, action: &Action) -> Result<()> {
    let game_dir = Builds::new(data.clone()).game_dir(build)?;
    match action {
        Action::Disable { file } => {
            content::set_enabled(&game_dir, Folder::Mods, file, false).map(|_| ())
        }
        Action::Delete { file } => remove(data, build, file),
        Action::Trust { sha1 } => trust(data, sha1),
        Action::DisableExtra { disable } => {
            for file in disable {
                content::set_enabled(&game_dir, Folder::Mods, file, false)?;
            }
            Ok(())
        }
        Action::Enable { file } => {
            content::set_enabled(&game_dir, Folder::Mods, file, true).map(|_| ())
        }
        _ => Err(Error::Other(
            "это действие выполняется через каталог".into(),
        )),
    }
}

/// Обновить моды: новые версии из каталога, старые файлы — из сборки (свои
/// старые файлы уезжают в библиотеку). `only` — конкретные версии; пусто —
/// все обновления, кроме закреплённых модов.
pub async fn update(
    dl: &Downloader,
    data: &DataDir,
    build: &str,
    only: &[(String, String)],
    progress: &(dyn Fn(crate::install::Event) + Sync),
) -> Result<Vec<String>> {
    let pairs: Vec<(String, String)> = if only.is_empty() {
        let r = report(dl, data, build, true).await?;
        r.mods
            .into_iter()
            .filter(|m| m.enabled && !m.pinned)
            .filter_map(|m| m.update.map(|u| (u.version_id, m.file)))
            .collect()
    } else {
        only.to_vec()
    };
    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    let versions: Vec<String> = pairs.iter().map(|(v, _)| v.clone()).collect();
    let titles = catalog::install(
        dl,
        data,
        &Target::Build { id: build.into() },
        ProjectType::Mod,
        &versions,
        progress,
    )
    .await?;
    // Новые файлы легли; старые (если имя другое и файл ещё на месте) убираем.
    let game_dir = Builds::new(data.clone()).game_dir(build)?;
    let lib = Library::new(data);
    let new_files: HashSet<String> = lib
        .list()?
        .into_iter()
        .filter(|i| {
            i.source
                .as_ref()
                .is_some_and(|s| versions.contains(&s.version_id))
        })
        .map(|i| i.file)
        .collect();
    for (_, old) in &pairs {
        if !new_files.contains(old.trim_end_matches(".disabled"))
            && game_dir.join(Folder::Mods.dir()).join(old).exists()
        {
            remove(data, build, old)?;
        }
    }
    Ok(titles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builds::BuildSettings;
    use crate::modmeta::{Dep, ModEntry, RangeStyle};

    fn instance(loader: Loader, version: &str) -> Instance {
        Instance {
            id: "b".into(),
            name: "b".into(),
            version: "1.21.1".into(),
            loader,
            loader_version: Some(version.into()),
            group: None,
            pinned: false,
            created: 0,
            last_played: None,
            playtime: 0,
            settings: BuildSettings::default(),
            quick: false,
            pinned_mods: Vec::new(),
        }
    }

    fn fabric_mod(file: &str, id: &str, version: &str, depends: Vec<Dep>) -> Local {
        Local {
            file: file.into(),
            enabled: true,
            size: 1,
            modified: 0,
            sha1: format!("sha-{file}"),
            meta: JarMeta {
                loaders: vec![ModLoader::Fabric],
                mods: vec![ModEntry {
                    id: id.into(),
                    name: id.into(),
                    version: version.into(),
                    depends,
                }],
                ..Default::default()
            },
            malware: None,
            suspect: Vec::new(),
        }
    }

    fn dep(id: &str, kind: DepKind, range: &str) -> Dep {
        Dep {
            id: id.into(),
            kind,
            ranges: if range.is_empty() {
                vec![]
            } else {
                vec![range.into()]
            },
            style: RangeStyle::Semver,
        }
    }

    fn run(inst: &Instance, local: &[Local], shaders: bool) -> Report {
        check(&Context {
            instance: inst,
            local,
            known: &HashMap::new(),
            unknown: &HashSet::new(),
            updates: &HashMap::new(),
            trusted: &HashSet::new(),
            library: &HashMap::new(),
            fabric: None,
            bundled: HashMap::new(),
            shaders,
            online: false,
        })
    }

    /// Dynamic FPS просит MixinExtras, а он внутри загрузчика: запуск зря не
    /// останавливаем (найдено 27.12.2026 на настоящей игре).
    #[test]
    fn mixinextras_comes_with_the_loader() {
        let fps = |range: &str| {
            [fabric_mod(
                "dynamic-fps.jar",
                "dynamic_fps",
                "3.11.4",
                vec![dep("mixinextras", DepKind::Required, range)],
            )]
        };
        let ask = |inst: &Instance, local: &[Local], bundled: &[(&str, &str)]| {
            check(&Context {
                instance: inst,
                local,
                known: &HashMap::new(),
                unknown: &HashSet::new(),
                updates: &HashMap::new(),
                trusted: &HashSet::new(),
                library: &HashMap::new(),
                fabric: None,
                bundled: bundled
                    .iter()
                    .map(|(i, v)| (i.to_string(), v.to_string()))
                    .collect(),
                shaders: false,
                online: false,
            })
            .issues
            .into_iter()
            .filter(|i| i.level == Level::Block)
            .map(|i| (i.text, i.action))
            .collect::<Vec<_>>()
        };
        let new = instance(Loader::Fabric, "0.16.10");
        let own = [("mixinextras", "0.4.1")];
        assert_eq!(ask(&new, &fps(">=0.3.2"), &own), []);
        // Загрузчик ещё не скачан.
        assert_eq!(ask(&new, &fps(">=0.3.2"), &[]), []);
        assert_eq!(ask(&instance(Loader::Quilt, "0.30.2"), &fps(""), &[]), []);
        // Нужна версия новее, чем в загрузчике, — менять загрузчик, а не искать мод.
        let r = ask(&new, &fps(">=0.5.0"), &own);
        assert!(
            r.len() == 1 && r[0].0.contains("0.16.10 он 0.4.1") && r[0].1 == Some(Action::Loader),
            "{r:?}"
        );
        // Другой мод принёс свою копию — версию не знаем и не запрещаем.
        let mut both = fps(">=0.5.0").to_vec();
        let mut lib = fabric_mod("lib.jar", "lib", "1", vec![]);
        lib.meta.provides = vec!["mixinextras".into()];
        both.push(lib);
        assert_eq!(ask(&new, &both, &own), []);
        // Старый Fabric Loader его и правда не приносит.
        let r = ask(&instance(Loader::Fabric, "0.14.22"), &fps(">=0.3.2"), &[]);
        assert!(
            r.len() == 1 && r[0].0.contains("с версии 0.15") && r[0].1 == Some(Action::Loader),
            "{r:?}"
        );
    }

    /// Что приносит загрузчик, читается из его jar.
    #[test]
    fn loader_jar_tells_what_it_brings() {
        use std::io::Write;
        let zipped = |files: &[(&str, &[u8])]| {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for (name, body) in files {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(body).unwrap();
            }
            zip.finish().unwrap().into_inner()
        };
        let inner = zipped(&[(
            "fabric.mod.json",
            br#"{"schemaVersion":1,"id":"mixinextras","version":"0.4.1"}"#,
        )]);
        let loader = zipped(&[
            (
                "fabric.mod.json",
                br#"{"id":"fabricloader","version":"0.16.10","jars":[{"file":"META-INF/jars/mixinextras-fabric-0.4.1.jar"}]}"#,
            ),
            ("META-INF/jars/mixinextras-fabric-0.4.1.jar", &inner),
        ]);
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path());
        let ask = || crate::loaders::bundled(&data, Loader::Fabric, "0.16.10");
        assert!(ask().is_empty(), "ещё не скачан");
        let path = data
            .libraries()
            .join("net/fabricmc/fabric-loader/0.16.10/fabric-loader-0.16.10.jar");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, loader).unwrap();
        assert_eq!(
            ask(),
            HashMap::from([("mixinextras".to_string(), "0.4.1".to_string())])
        );
    }

    /// Один кривой jar не ломает список модов сборки.
    #[test]
    fn odd_jar_does_not_break_the_list() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path());
        let loader = crate::builds::LoaderChoice {
            loader: Loader::Fabric,
            version: Some("0.16.10".into()),
        };
        let build = Builds::new(data.clone())
            .create("T", "1.21.1", loader, None)
            .unwrap();
        let dir = data.instance(&build.id).join("mods");
        std::fs::create_dir_all(&dir).unwrap();
        for (jar, entry, text) in [
            ("good.jar", "fabric.mod.json", r#"{"id":"good"}"#),
            ("odd1.jar", "fabric.mod.json", "[]"),
            ("odd2.jar", "quilt.mod.json", r#"{"quilt_loader":"x"}"#),
        ] {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(dir.join(jar)).unwrap());
            zip.start_file(entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        let found = local(&data, &build.id).unwrap();
        assert_eq!(found.len(), 3);
        let good = found.iter().find(|l| l.file == "good.jar").unwrap();
        assert_eq!(good.meta.mods[0].id, "good");

        // И паника при разборе одного файла остаётся его делом.
        assert_eq!(guarded(&dir, |_| 7), Some(7));
        assert_eq!(guarded(&dir, |_| -> u32 { panic!("проверка") }), None);
    }

    /// Inventory Totem и Collective — один jar под Fabric, Forge и NeoForge.
    /// В сборке NeoForge им не нужен Fabric API (замечание автора 25.12.2026).
    #[tokio::test]
    async fn multi_loader_jar_needs_only_its_own_loader() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path());
        let toml = "[[mods]]\nmodId=\"inventorytotem\"\nversion=\"3.7\"\ndisplayName=\"Inventory Totem\"\n[[dependencies.inventorytotem]]\nmodId=\"collective\"\ntype=\"required\"\nversionRange=\"[1,)\"\n";
        let fabric = r#"{"id":"inventorytotem","version":"3.7","depends":{"fabric-api":"*","collective":"*"}}"#;
        let dl = Downloader::new(crate::download::DownloadOptions::default()).unwrap();
        for (loader, version, want) in [
            (Loader::NeoForge, "26.1.2.130", vec!["collective"]),
            (Loader::Fabric, "0.19.3", vec!["fabric-api", "collective"]),
        ] {
            let choice = crate::builds::LoaderChoice {
                loader,
                version: Some(version.into()),
            };
            let build = Builds::new(data.clone())
                .create("T", "26.1.2", choice, None)
                .unwrap();
            let dir = data.instance(&build.id).join("mods");
            std::fs::create_dir_all(&dir).unwrap();
            let mut zip =
                zip::ZipWriter::new(std::fs::File::create(dir.join("totem.jar")).unwrap());
            for (name, text) in [
                ("fabric.mod.json", fabric),
                ("META-INF/neoforge.mods.toml", toml),
                ("META-INF/mods.toml", toml),
            ] {
                zip.start_file(name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(text.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
            let r = report(&dl, &data, &build.id, false).await.unwrap();
            let mut asked: Vec<&str> = r
                .issues
                .iter()
                .filter(|i| i.level == Level::Block)
                .filter_map(|i| match &i.action {
                    Some(Action::Search { query }) => Some(query.as_str()),
                    _ => None,
                })
                .collect();
            let mut want = want;
            asked.sort();
            want.sort();
            assert_eq!(asked, want, "{loader:?}: {:?}", r.issues);
        }
    }

    /// Сборка на Quilt: моды Fabric подходят, копии и второй Fabric API — нет.
    #[test]
    fn quilt_takes_fabric_mods() {
        let inst = instance(Loader::Quilt, "0.30.2");
        let needs = |id: &str, range: &str| vec![dep(id, DepKind::Required, range)];
        let quilt_mod = |file: &str, id: &str, depends: Vec<Dep>| {
            let mut l = fabric_mod(file, id, "1.0", depends);
            l.meta.loaders = vec![ModLoader::Quilt];
            l
        };
        let blocks = |inst: &Instance, local: &[Local]| -> Vec<String> {
            run(inst, local, false)
                .issues
                .into_iter()
                .filter(|i| i.level == Level::Block)
                .map(|i| i.text)
                .collect()
        };
        // Какую версию Fabric Loader заменяет Quilt, знает только он сам.
        let sodium = fabric_mod("s.jar", "sodium", "0.6", needs("fabricloader", ">=99"));
        let own = quilt_mod("own.jar", "own", needs("quilt_loader", ">=0.26"));
        assert_eq!(blocks(&inst, &[sodium, own.clone()]), [""; 0]);

        let new = quilt_mod("new.jar", "new", needs("quilt_loader", ">=0.31"));
        let text = blocks(&inst, &[new]);
        assert!(
            text.len() == 1 && text[0].contains("Quilt >=0.31"),
            "{text:?}"
        );

        // Мод только под Quilt в сборке Fabric не загрузится.
        let fabric = instance(Loader::Fabric, "0.19.5");
        assert_eq!(blocks(&fabric, &[own]).len(), 1);

        // Fabric сам берёт подходящую копию мода, Quilt останавливается.
        let twice = [
            fabric_mod("a1.jar", "a", "1.0", vec![]),
            fabric_mod("a2.jar", "a", "1.1", vec![]),
        ];
        assert_eq!(blocks(&inst, &twice).len(), 1);
        assert_eq!(blocks(&fabric, &twice).len(), 0);

        // Копия того же файла: версии равны, различаем по именам.
        let same = [
            fabric_mod("a — копия.jar", "a", "1.0", vec![]),
            fabric_mod("a.jar", "a", "1.0", vec![]),
        ];
        let text = blocks(&inst, &same);
        assert!(
            text[0].contains("Оставьте «a.jar», выключите «a — копия.jar»"),
            "{text:?}"
        );

        // Quilt 0.20.1 заменяет только Fabric Loader 0.14.22 (проверка автора).
        let sodium = [fabric_mod(
            "s.jar",
            "sodium",
            "0.8",
            needs("fabricloader", ">=0.16.0"),
        )];
        let level = |fabric: &str| {
            check(&Context {
                instance: &inst,
                local: &sodium,
                known: &HashMap::new(),
                unknown: &HashSet::new(),
                updates: &HashMap::new(),
                trusted: &HashSet::new(),
                library: &HashMap::new(),
                fabric: Some(fabric.into()),
                bundled: HashMap::new(),
                shaders: false,
                online: false,
            })
            .blocking()
            .iter()
            .map(|i| (i.text.clone(), i.action.clone()))
            .collect::<Vec<_>>()
        };
        assert_eq!(level("0.19.5"), []);
        let old = level("0.14.22");
        assert!(
            old.len() == 1
                && old[0].0.contains("заменяет только 0.14.22")
                && old[0].1 == Some(Action::Loader),
            "{old:?}"
        );

        let both = [
            quilt_mod("qfapi.jar", "quilted_fabric_api", vec![]),
            fabric_mod("fapi.jar", "fabric-api", "0.92.2", vec![]),
        ];
        let r = run(&inst, &both, false);
        assert!(
            r.issues
                .iter()
                .any(|i| matches!(&i.action, Some(Action::Disable { file }) if file == "fapi.jar"))
        );
    }

    #[test]
    fn finds_problems() {
        let inst = instance(Loader::Fabric, "0.16.10");
        let mods = vec![
            fabric_mod(
                "iris.jar",
                "iris",
                "1.8",
                vec![
                    dep("fabricloader", DepKind::Required, ">=0.17"),
                    dep("minecraft", DepKind::Required, "1.21.1"),
                    dep("sodium", DepKind::Required, ""),
                ],
            ),
            fabric_mod("a1.jar", "dup", "1.0", vec![]),
            fabric_mod("a2.jar", "dup", "1.2", vec![]),
        ];
        let r = run(&inst, &mods, false);
        let texts: Vec<&str> = r.issues.iter().map(|i| i.text.as_str()).collect();
        // Forge-стиль: «[1.21,1.21.1)» на 1.21.1 — та же линейка, не ошибка.
        let iris_mc = Dep {
            id: "minecraft".into(),
            kind: DepKind::Required,
            ranges: vec!["[1.21,1.21.1)".into()],
            style: RangeStyle::Maven,
        };
        assert!(mc_ok(&iris_mc, "1.21.1"));
        assert!(!mc_ok(&iris_mc, "1.20.1"));
        assert!(
            texts.iter().any(|t| t.contains("Fabric >=0.17")),
            "{texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("нужен мод «sodium»")),
            "{texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.contains("не для Minecraft")),
            "1.21.1 подходит"
        );
        let dup = r
            .issues
            .iter()
            .find(|i| i.text.contains("стоит 2 раза"))
            .unwrap();
        assert_eq!(
            dup.action,
            Some(Action::DisableExtra {
                disable: vec!["a1.jar".into()]
            })
        );
        // Fabric сам выбирает подходящую копию: копии — предупреждение.
        assert_eq!(dup.level, Level::Warn);
        assert!(
            r.issues
                .iter()
                .filter(|i| i.file.as_deref() != Some("a2.jar"))
                .all(|i| i.level == Level::Block)
        );

        // Sodium поставили — зависимость закрыта; мод Fabric в Forge-сборке — ошибка.
        let mut fixed = mods.clone();
        fixed.push(fabric_mod("sodium.jar", "sodium", "0.6", vec![]));
        // Нужна версия новее, чем стоит.
        let mut needs_new = fixed.clone();
        needs_new.push(fabric_mod(
            "addon.jar",
            "addon",
            "1",
            vec![dep("sodium", DepKind::Required, ">=0.7")],
        ));
        let r = run(&inst, &needs_new, false);
        assert!(
            r.issues
                .iter()
                .any(|i| i.text.contains("версии >=0.7, а стоит 0.6"))
        );
        let r = run(&inst, &fixed, true);
        assert!(!r.issues.iter().any(|i| i.text.contains("sodium»")));
        assert!(
            !r.issues.iter().any(|i| i.text.contains("шейдеры")),
            "Iris стоит"
        );

        let forge = instance(Loader::Forge, "47.4.10");
        let r = run(&forge, &fixed[3..], true);
        assert!(r.issues.iter().any(|i| i.text.contains("мод для Fabric")));
        assert!(r.issues.iter().any(|i| i.text.contains("нет мода Oculus")));
    }

    #[test]
    fn malware_blocks_and_vanilla_needs_loader() {
        let inst = instance(Loader::Vanilla, "");
        let mut bad = fabric_mod("bad.jar", "bad", "1", vec![]);
        bad.malware = Some("fractureiser".into());
        let r = run(&inst, &[bad], false);
        assert_eq!(r.issues.len(), 2);
        assert!(
            r.issues
                .iter()
                .any(|i| matches!(i.action, Some(Action::Delete { .. })))
        );
        assert!(
            r.issues
                .iter()
                .any(|i| matches!(i.action, Some(Action::Loader)))
        );
    }

    /// Случаи из настоящей сборки автора (Fabric 1.21.10, 17.10.2026): игра
    /// с ними запускается, лаунчер не должен ничего блокировать.
    #[test]
    fn real_fabric_build_has_no_false_alarms() {
        let inst = instance(Loader::Fabric, "0.19.5");
        let mut inst = inst;
        inst.version = "1.21.10".into();
        let breaks = |id: &str, range: &str| Dep {
            id: id.into(),
            kind: DepKind::Breaks,
            ranges: vec![range.into()],
            style: RangeStyle::Semver,
        };
        let mc = |range: &str| dep("minecraft", DepKind::Required, range);
        let mods = vec![
            fabric_mod(
                "appleskin.jar",
                "appleskin",
                "3.0.7+mc1.21.9",
                vec![breaks("roughlyenoughitems", "<6.0.306-alpha")],
            ),
            fabric_mod("rei.jar", "roughlyenoughitems", "21.9.812", vec![]),
            fabric_mod(
                "cullleaves.jar",
                "cullleaves",
                "4.1.0",
                vec![breaks("sodium", "<0.6.0")],
            ),
            fabric_mod("sodium.jar", "sodium", "0.7.3+mc1.21.10", vec![]),
            fabric_mod(
                "malilib.jar",
                "malilib",
                "0.26.6",
                vec![breaks("iris", "<1.9.4-")],
            ),
            fabric_mod(
                "iris.jar",
                "iris",
                "1.9.6+mc1.21.9",
                vec![breaks("worldeditcui", "<1.18.1")],
            ),
            fabric_mod(
                "itemscroller.jar",
                "itemscroller",
                "0.29.2",
                vec![breaks("malilib", "<0.26.3-")],
            ),
            fabric_mod(
                "wecui.jar",
                "worldeditcui",
                "1.21.10+01",
                vec![Dep {
                    id: "worldedit".into(),
                    kind: DepKind::Breaks,
                    ranges: vec!["7.3.1".into(), "7.3.16".into()],
                    style: RangeStyle::Semver,
                }],
            ),
            fabric_mod("worldedit.jar", "worldedit", "7.3.17+7262-c7fbe08", vec![]),
            fabric_mod(
                "esb-21.10.jar",
                "easyshulkerboxes",
                "21.10.1",
                vec![mc(">=1.21.10- <1.21.11-")],
            ),
            fabric_mod(
                "esb-21.11.jar",
                "easyshulkerboxes",
                "21.11.0",
                vec![
                    mc(">=1.21.11- <1.21.12-"),
                    dep("puzzleslib", DepKind::Required, ">=21.11.2"),
                ],
            ),
            fabric_mod("puzzleslib.jar", "puzzleslib", "21.10.8", vec![]),
        ];
        let r = run(&inst, &mods, false);
        let blocking: Vec<&str> = r.blocking().iter().map(|i| i.text.as_str()).collect();
        assert!(blocking.is_empty(), "{blocking:?}");
        // Лишняя копия — под 1.21.11; выключить надо её, а не подходящую.
        let dup = r
            .issues
            .iter()
            .find(|i| matches!(i.action, Some(Action::DisableExtra { .. })))
            .expect("копии найдены");
        assert_eq!(
            dup.action,
            Some(Action::DisableExtra {
                disable: vec!["esb-21.11.jar".into()]
            })
        );

        // А попавшая в диапазон версия — несовместимость.
        let mut old = mods.clone();
        old[1] = fabric_mod("rei.jar", "roughlyenoughitems", "6.0.100", vec![]);
        assert!(
            run(&inst, &old, false)
                .blocking()
                .iter()
                .any(|i| i.text.contains("roughlyenoughitems"))
        );
    }

    /// XaeroPlus требует World Map ровно 1.39.17: обновление не предлагаем.
    #[test]
    fn exact_dependency_holds_update() {
        let inst = instance(Loader::Fabric, "0.19.5");
        let wm = fabric_mod("wm.jar", "xaeroworldmap", "1.39.17", vec![]);
        let plus = fabric_mod(
            "plus.jar",
            "xaeroplus",
            "2.29.1",
            vec![dep("xaeroworldmap", DepKind::Required, "1.39.17")],
        );
        let updates = HashMap::from([(
            wm.sha1.clone(),
            Update {
                version_id: "new".into(),
                version_number: "1.47.0".into(),
            },
        )]);
        let ask = |list: &[Local]| {
            check(&Context {
                instance: &inst,
                local: list,
                known: &HashMap::new(),
                unknown: &HashSet::new(),
                updates: &updates,
                trusted: &HashSet::new(),
                library: &HashMap::new(),
                fabric: None,
                bundled: HashMap::new(),
                shaders: false,
                online: true,
            })
        };
        let r = ask(&[wm.clone(), plus]);
        assert!(
            r.mods.iter().all(|m| m.update.is_none()),
            "держит XaeroPlus"
        );
        let r = ask(&[wm]);
        assert!(r.mods[0].update.is_some(), "без XaeroPlus обновлять можно");
        assert!(caps(&dep("x", DepKind::Required, "<0.27")));
        assert!(!caps(&dep("x", DepKind::Required, ">=0.134.0")));
        assert!(!caps(&dep("x", DepKind::Required, "*")));
    }

    /// Подозрительный код: явное — всем, косвенное — только не из каталога.
    #[test]
    fn suspect_code_rules() {
        let inst = instance(Loader::Fabric, "0.16.10");
        let finding = |strength, what: &str| Finding {
            strength,
            what: what.into(),
            at: "a/A.class".into(),
        };
        let mut m = fabric_mod("x.jar", "x", "1", vec![]);
        m.suspect = vec![
            finding(
                Strength::Strong,
                "ищет файлы с чужими данными: токены Discord",
            ),
            finding(Strength::Weak, "запускает программы на компьютере"),
        ];
        let known = HashMap::from([(
            m.sha1.clone(),
            Known {
                project_id: "p".into(),
                version_id: "v".into(),
                title: "X".into(),
                version_number: "1".into(),
                version_type: "release".into(),
                icon_url: None,
                game_versions: vec!["1.21.1".into()],
                loaders: vec!["fabric".into()],
                requires: vec![],
                requires_exact: vec![],
                incompatible: vec![],
            },
        )]);
        let ask = |known: &HashMap<String, Known>,
                   unknown: &HashSet<String>,
                   trusted: &HashSet<String>| {
            check(&Context {
                instance: &inst,
                local: std::slice::from_ref(&m),
                known,
                unknown,
                updates: &HashMap::new(),
                trusted,
                library: &HashMap::new(),
                fabric: None,
                bundled: HashMap::new(),
                shaders: false,
                online: true,
            })
        };
        let none = HashSet::new();
        // С Modrinth: только явное.
        let r = ask(&known, &none, &none);
        assert_eq!(r.mods[0].suspect.len(), 1);
        assert!(
            r.issues
                .iter()
                .any(|i| i.text.contains("подозрительный код") && i.level == Level::Warn)
        );
        // Не опознан: явное отдельно, косвенное — в «не опознан».
        let unknown = HashSet::from([m.sha1.clone()]);
        let r = ask(&HashMap::new(), &unknown, &none);
        assert_eq!(r.mods[0].suspect.len(), 2);
        assert!(
            r.issues
                .iter()
                .any(|i| i.text.contains("не опознан") && i.text.contains("запускает программы"))
        );
        // Доверенному — без предупреждений, но что делает код, видно.
        let r = ask(&HashMap::new(), &unknown, &unknown);
        assert_eq!(r.mods[0].suspect.len(), 2);
        assert!(!r.issues.iter().any(|i| i.text.contains("подозрительный")));
    }

    #[test]
    fn damaged_catalog_file_offers_redownload_not_trust() {
        let inst = instance(Loader::Fabric, "0.16.10");
        let sodium = fabric_mod("sodium.jar", "sodium", "0.6", vec![]);
        let library = HashMap::from([(
            "sodium.jar".to_string(),
            ("other-sha".to_string(), "v1".to_string()),
        )]);
        let r = check(&Context {
            instance: &inst,
            local: &[sodium],
            known: &HashMap::new(),
            unknown: &HashSet::from(["sha-sodium.jar".to_string()]),
            updates: &HashMap::new(),
            trusted: &HashSet::new(),
            library: &library,
            fabric: None,
            bundled: HashMap::new(),
            shaders: false,
            online: true,
        });
        assert!(
            r.issues
                .iter()
                .any(|i| matches!(i.action, Some(Action::Redownload { .. })))
        );
        assert!(
            !r.issues
                .iter()
                .any(|i| matches!(i.action, Some(Action::Trust { .. }))),
            "испорченному файлу из каталога доверять не предлагаем"
        );
    }
}
