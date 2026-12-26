//! Сборки (разделы 5.5 и 6.2 ТЗ). Сборка — папка `instances/<id>/`: это
//! папка игры (миры, моды, настройки), а описание сборки лежит в ней же,
//! в `.majorlauncher.json`, — поэтому переносится вместе с папкой.
//!
//! Удалённые сборки живут в `trash/` 30 дней, архивные — в `archive/`
//! упакованными в zip, рядом с описанием (чтобы показывать их в списке,
//! не распаковывая).

use std::collections::BTreeSet;
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{Error, IoContext, Result, json};
use crate::paths::DataDir;

const META: &str = ".majorlauncher.json";
const COVER: &str = ".cover.png";
/// Запись о сборке в корзине — в самой папке сборки.
const TRASH_META: &str = ".trash.json";
/// Сколько дней сборка лежит в корзине, прежде чем удалиться насовсем.
pub const TRASH_DAYS: u64 = 30;
/// Папка «Быстрой игры» — общей ванильной сборки, где версия выбирается при
/// запуске (раздел 5.18 ТЗ). Названия сборок дают только латиницу, цифры и
/// «-», так что с обычной сборкой папка не совпадёт.
pub const QUICK_ID: &str = "_quick";

pub use crate::loaders::Loader;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instance {
    /// Имя папки: латиница, цифры и «-», без кириллицы — старые версии Forge
    /// падают, если в пути есть русские буквы.
    pub id: String,
    pub name: String,
    /// Версия игры.
    pub version: String,
    #[serde(default)]
    pub loader: Loader,
    /// Версия загрузчика (`0.16.10`, `47.4.0`); у ванили нет.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader_version: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    /// Секунды с 1970 года.
    pub created: u64,
    #[serde(default)]
    pub last_played: Option<u64>,
    /// Время в игре, секунды.
    #[serde(default)]
    pub playtime: u64,
    #[serde(default, skip_serializing_if = "BuildSettings::is_default")]
    pub settings: BuildSettings,
    /// «Быстрая игра»: версия меняется при каждом запуске.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quick: bool,
    /// Моды, которые не обновлять (id проектов Modrinth).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_mods: Vec<String>,
}

/// Настройки сборки, которые переопределяют общие (вкладка «Настройки сборки»).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildSettings {
    /// Память для игры, МБ; `None` — как в общих настройках.
    #[serde(default)]
    pub memory_mb: Option<u32>,
    /// Аргументы JVM; `None` — как в общих настройках.
    #[serde(default)]
    pub jvm_args: Option<String>,
    /// Свои настройки игры: общий профиль в эту сборку не пишется.
    #[serde(default)]
    pub own_options: bool,
    /// Свой список серверов вместо общего.
    #[serde(default)]
    pub own_servers: bool,
}

impl BuildSettings {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Active,
    Archived,
}

/// Сборка для списка в окне.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    #[serde(flatten)]
    pub instance: Instance,
    pub state: State,
    pub has_cover: bool,
    /// Размер архива — у архивных сборок он известен сразу.
    pub archive_size: Option<u64>,
    /// Включённых модов (у архивных не считается).
    pub mods: Option<u32>,
    /// Версия до 1.6: текстурпаки вместо ресурспаков, папка игры — `.minecraft`.
    pub legacy: bool,
}

/// Сколько включённых модов в папке сборки — только по именам, без чтения jar.
fn enabled_mods(game_dir: &Path) -> u32 {
    std::fs::read_dir(game_dir.join("mods")).map_or(0, |read| {
        read.flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .to_lowercase()
                    .ends_with(".jar")
            })
            .count() as u32
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashEntry {
    /// Имя папки в корзине.
    pub trash_id: String,
    pub instance: Instance,
    pub deleted_at: u64,
    /// Сколько места занимает, байт (считается при показе корзины).
    #[serde(default)]
    pub size: u64,
}

/// Что поменять в сборке. `None` — не трогать.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Patch {
    pub name: Option<String>,
    /// `Some(None)` — убрать из группы.
    #[serde(default, with = "double_option")]
    pub group: Option<Option<String>>,
    pub pinned: Option<bool>,
    pub settings: Option<BuildSettings>,
    /// Сменить загрузчик или его версию.
    pub loader: Option<LoaderChoice>,
}

/// Загрузчик сборки: какой и какой версии (у ванили версии нет).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoaderChoice {
    pub loader: Loader,
    #[serde(default)]
    pub version: Option<String>,
}

impl LoaderChoice {
    fn checked(self) -> Result<(Loader, Option<String>)> {
        let version = self
            .version
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        match (self.loader, version) {
            (Loader::Vanilla, _) => Ok((Loader::Vanilla, None)),
            (_, Some(v)) if !crate::paths::version_ok(&v) => Err(Error::Other(format!(
                "недопустимая версия загрузчика «{v}»"
            ))),
            (loader, Some(v)) => Ok((loader, Some(v))),
            (loader, None) => Err(Error::Other(format!(
                "не выбрана версия {}",
                loader.title()
            ))),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ArchiveMeta {
    instance: Instance,
    archived_at: u64,
    size: u64,
}

/// Порядок групп, в том числе пустых (пустая группа нигде больше не видна).
#[derive(Debug, Default, Serialize, Deserialize)]
struct GroupsFile {
    #[serde(default)]
    groups: Vec<String>,
}

/// Сборка, которую не открыть: её описание испорчено, и запасная копия тоже.
/// Папка с мирами и модами при этом цела.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Broken {
    /// Имя папки (у архивной — архива).
    pub id: String,
    pub archived: bool,
    pub error: String,
}

/// Где ещё, кроме рабочих сборок, лежат моды.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    Archive,
    Trash,
    /// Папка сборки, которую не открыть (описание испорчено), и «Быстрая игра».
    Other,
}

/// Сборка не на виду: в архиве (`path` — zip), в корзине или испорченная.
pub(crate) struct Shelf {
    pub name: String,
    pub place: Place,
    pub path: PathBuf,
}

pub struct Builds {
    data: DataDir,
}

/// Описание сборки правят окно, закрывшаяся игра (время в игре) и фоновые
/// обновления — без замка две правки сразу затирали бы друг друга. Держится на
/// всё «прочитать — поменять — записать».
static EDIT: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn edit_lock() -> std::sync::MutexGuard<'static, ()> {
    EDIT.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn not_quick(id: &str) -> Result<()> {
    if id == QUICK_ID {
        return Err(Error::Other(
            "«Быструю игру» нельзя удалить или убрать в архив; её мир можно скопировать в сборку"
                .into(),
        ));
    }
    Ok(())
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Builds {
    pub fn new(data: DataDir) -> Self {
        Self { data }
    }

    /// Все сборки: рабочие и архивные. Папки, созданные `mlcli` без описания,
    /// подхватываются как сборки, если такая версия игры уже скачана. Сборка с
    /// испорченным описанием остальных не прячет — она в [`Builds::broken`].
    pub fn list(&self) -> Result<Vec<Entry>> {
        let mut out = Vec::new();
        for dir in subdirs(&self.data.instances())? {
            let Some(id) = dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            let instance = match read_meta(&dir) {
                Ok(Some(i)) => i,
                Ok(None) => match self.adopt(&id, &dir) {
                    Ok(Some(i)) => i,
                    Ok(None) => continue,
                    Err(e) => {
                        tracing::warn!("папка {id} не подхватилась как сборка: {e}");
                        continue;
                    }
                },
                Err(_) => continue,
            };
            out.push(Entry {
                has_cover: dir.join(COVER).exists(),
                mods: Some(enabled_mods(&dir)),
                legacy: crate::launch::legacy_layout(&self.data, &instance.version),
                instance,
                state: State::Active,
                archive_size: None,
            });
        }
        for meta in files_with_ext(&self.data.archive(), "json")? {
            let Ok(m) = read_archive_meta(&meta) else {
                continue;
            };
            out.push(Entry {
                has_cover: meta.with_extension("png").exists(),
                instance: m.instance,
                state: State::Archived,
                archive_size: Some(m.size),
                mods: None,
                legacy: false,
            });
        }
        Ok(out)
    }

    /// Сборки, которых нет в [`Builds::list`]: их описание не читается.
    pub fn broken(&self) -> Result<Vec<Broken>> {
        let name = |path: &Path, archived: bool, error: Error| Broken {
            id: path
                .file_stem()
                .filter(|_| archived)
                .or(path.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            archived,
            error: error.to_string(),
        };
        let mut out = Vec::new();
        for dir in subdirs(&self.data.instances())? {
            if let Err(e) = read_meta(&dir) {
                out.push(name(&dir, false, e));
            }
        }
        for meta in files_with_ext(&self.data.archive(), "json")? {
            if let Err(e) = read_archive_meta(&meta) {
                out.push(name(&meta, true, e));
            }
        }
        Ok(out)
    }

    /// Папка без описания, но с уже скачанной версией (так их создаёт `mlcli`).
    fn adopt(&self, id: &str, dir: &Path) -> Result<Option<Instance>> {
        if !self.data.version_json(id).exists() {
            return Ok(None);
        }
        let created = std::fs::metadata(dir)
            .and_then(|m| m.created())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or_else(now, |d| d.as_secs());
        // Версия с загрузчиком (её поставил `mlcli launch --loader`).
        let (loader, version, loader_version) = match crate::loaders::parse_version_id(id) {
            Some((loader, game, v)) => (loader, game, Some(v)),
            None => (Loader::Vanilla, id.to_string(), None),
        };
        let instance = Instance {
            id: id.to_string(),
            name: id.to_string(),
            version,
            loader,
            loader_version,
            group: None,
            pinned: false,
            created,
            last_played: None,
            playtime: 0,
            settings: BuildSettings::default(),
            quick: false,
            pinned_mods: Vec::new(),
        };
        write_meta(dir, &instance)?;
        Ok(Some(instance))
    }

    pub fn get(&self, id: &str) -> Result<Instance> {
        read_meta(&self.data.instance(id))?.ok_or_else(|| Error::BuildNotFound(id.to_string()))
    }

    pub fn create(
        &self,
        name: &str,
        version: &str,
        loader: LoaderChoice,
        group: Option<&str>,
    ) -> Result<Instance> {
        let name = clean_name(name)?;
        if version.trim().is_empty() {
            return Err(Error::Other("не выбрана версия игры".into()));
        }
        if !crate::paths::version_ok(version.trim()) {
            return Err(Error::Other(format!(
                "недопустимая версия игры «{version}»"
            )));
        }
        let (loader, loader_version) = loader.checked()?;
        let id = self.free_id(&slug(&name))?;
        let instance = Instance {
            id: id.clone(),
            name,
            version: version.trim().to_string(),
            loader,
            loader_version,
            group: clean_group(group),
            pinned: false,
            created: now(),
            last_played: None,
            playtime: 0,
            settings: BuildSettings::default(),
            quick: false,
            pinned_mods: Vec::new(),
        };
        let dir = self.data.instance(&id);
        std::fs::create_dir_all(&dir).at(&dir)?;
        write_meta(&dir, &instance)?;
        // Сборка уже есть: ошибка дальше — не повод считать, что её не создали
        // (игрок нажал бы ещё раз и получил вторую).
        if let Err(e) = self.remember_group(instance.group.as_deref()) {
            tracing::warn!("группа сборки «{}» не запомнилась: {e}", instance.name);
        }
        // Ресурспаки и шейдеры «во всех сборках» — сразу, не дожидаясь запуска.
        if let Err(e) = crate::library::Library::new(&self.data).link_into(&id, &dir) {
            tracing::warn!("паки в «{}» лягут при запуске: {e}", instance.name);
        }
        Ok(instance)
    }

    pub fn update(&self, id: &str, patch: Patch) -> Result<Instance> {
        let _lock = edit_lock();
        let mut instance = self.get(id)?;
        if let Some(name) = patch.name {
            instance.name = clean_name(&name)?;
        }
        if let Some(group) = patch.group {
            instance.group = clean_group(group.as_deref());
        }
        if let Some(pinned) = patch.pinned {
            instance.pinned = pinned;
        }
        if let Some(choice) = patch.loader {
            if instance.quick {
                return Err(Error::Other(
                    "«Быстрая игра» — только ванилла: для модов сделайте сборку".into(),
                ));
            }
            (instance.loader, instance.loader_version) = choice.checked()?;
        }
        if let Some(settings) = patch.settings {
            crate::config::check_memory(settings.memory_mb)?;
            let jvm_args = settings
                .jvm_args
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty());
            instance.settings = BuildSettings {
                jvm_args,
                ..settings
            };
        }
        write_meta(&self.data.instance(id), &instance)?;
        self.remember_group(instance.group.as_deref())?;
        Ok(instance)
    }

    /// Вернуть версию игры, загрузчик и закреплённые моды — при откате к снапшоту.
    pub(crate) fn set_state(
        &self,
        id: &str,
        version: &str,
        loader: Loader,
        loader_version: Option<String>,
        pinned_mods: Vec<String>,
    ) -> Result<Instance> {
        let _lock = edit_lock();
        let mut instance = self.get(id)?;
        instance.version = version.to_string();
        instance.loader = loader;
        instance.loader_version = loader_version;
        instance.pinned_mods = pinned_mods;
        write_meta(&self.data.instance(id), &instance)?;
        Ok(instance)
    }

    /// Закрепить мод (id проекта Modrinth): «Обновить всё» его пропускает.
    pub fn pin_mod(&self, id: &str, project: &str, pinned: bool) -> Result<Instance> {
        let _lock = edit_lock();
        let mut instance = self.get(id)?;
        instance.pinned_mods.retain(|p| p != project);
        if pinned {
            instance.pinned_mods.push(project.to_string());
        }
        write_meta(&self.data.instance(id), &instance)?;
        Ok(instance)
    }

    /// Отметить игру: `start` — когда запущена, `seconds` — сколько длилась
    /// (0 — игра только началась). Сборку могли удалить, пока шла игра, —
    /// тогда отмечать нечего, время останется в общей статистике.
    pub fn record_play(&self, id: &str, start: u64, seconds: u64) -> Result<()> {
        let _lock = edit_lock();
        let dir = self.data.instance(id);
        let Some(mut instance) = read_meta(&dir)? else {
            return Ok(());
        };
        instance.last_played = Some(start);
        instance.playtime += seconds;
        write_meta(&dir, &instance)
    }

    /// Папка игры сборки: миры, настройки, скриншоты, логи. У версий до 1.6 —
    /// `<сборка>\.minecraft` ([`crate::launch::home_dir`]).
    pub fn game_dir(&self, id: &str) -> Result<PathBuf> {
        let instance = self.get(id)?;
        Ok(crate::launch::home_dir(&self.data, &instance))
    }

    /// «Быстрая игра» с выбранной версией: создаётся при первом запуске,
    /// дальше просто запоминает последнюю версию.
    pub fn quick(&self, version: &str) -> Result<Instance> {
        let version = version.trim();
        if version.is_empty() {
            return Err(Error::Other("не выбрана версия игры".into()));
        }
        let _lock = edit_lock();
        let dir = self.data.instance(QUICK_ID);
        let instance = match read_meta(&dir)? {
            Some(mut i) => {
                i.version = version.to_string();
                i
            }
            None => Instance {
                id: QUICK_ID.into(),
                name: "Быстрая игра".into(),
                version: version.to_string(),
                loader: Loader::Vanilla,
                loader_version: None,
                group: None,
                pinned: false,
                created: now(),
                last_played: None,
                playtime: 0,
                settings: BuildSettings::default(),
                quick: true,
                pinned_mods: Vec::new(),
            },
        };
        std::fs::create_dir_all(&dir).at(&dir)?;
        write_meta(&dir, &instance)?;
        Ok(instance)
    }

    /// Копия сборки со всеми мирами и настройками. Время в игре не копируется.
    pub fn duplicate(&self, id: &str) -> Result<Instance> {
        let source = self.get(id)?;
        let name = format!("{} (копия)", source.name);
        let new_id = self.free_id(&slug(&name))?;
        let dir = self.data.instance(&new_id);
        copy_dir(&self.data.instance(id), &dir)?;
        let copy = Instance {
            quick: false,
            pinned_mods: Vec::new(),
            id: new_id,
            name,
            created: now(),
            last_played: None,
            playtime: 0,
            pinned: false,
            ..source
        };
        write_meta(&dir, &copy)?;
        Ok(copy)
    }

    /// Переместить в корзину. Папка переезжает целиком — мгновенно, если
    /// корзина на том же диске (она всегда в той же папке данных).
    pub fn trash(&self, id: &str) -> Result<()> {
        not_quick(id)?;
        let instance = self.get(id)?;
        let deleted_at = now();
        let trash_id = format!("{id}__{deleted_at}");
        let target = self.data.trash().join(&trash_id);
        std::fs::create_dir_all(self.data.trash()).at(&self.data.trash())?;
        let source = self.data.instance(id);
        std::fs::rename(&source, &target).at(&source)?;
        let entry = TrashEntry {
            trash_id,
            instance,
            deleted_at,
            size: 0,
        };
        crate::paths::write_atomic(
            &target.join(TRASH_META),
            &serde_json::to_vec_pretty(&entry).expect("сериализуется"),
        )
    }

    /// Все сборки, кроме рабочих. По папкам и архивам, а не по описаниям:
    /// моды сборки с испорченным описанием тоже нужны.
    pub(crate) fn shelves(&self) -> Result<Vec<Shelf>> {
        let folder = |p: &Path| {
            p.file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let mut out = Vec::new();
        for path in files_with_ext(&self.data.archive(), "zip")? {
            let meta = read_archive_meta(&path.with_extension("json"));
            out.push(Shelf {
                name: meta.map_or_else(|_| folder(&path), |m| m.instance.name),
                place: Place::Archive,
                path,
            });
        }
        for path in subdirs(&self.data.trash())? {
            out.push(Shelf {
                name: read_trash_entry(&path).map_or_else(|| folder(&path), |e| e.instance.name),
                place: Place::Trash,
                path,
            });
        }
        for path in subdirs(&self.data.instances())? {
            let name = match read_meta(&path) {
                Ok(Some(i)) if !i.quick => continue,
                Ok(Some(i)) => i.name,
                _ => folder(&path),
            };
            out.push(Shelf {
                name,
                place: Place::Other,
                path,
            });
        }
        Ok(out)
    }

    /// Все сборки до одной: рабочие, «Быстрая игра», архив и корзина. Хоть
    /// одна не читается — ошибка: по неполному списку судить о ненужном нельзя.
    pub(crate) fn every(&self) -> Result<Vec<Instance>> {
        if let Some(b) = self.broken()?.first() {
            return Err(crate::space::unreadable(&format!(
                "«{}»: {}",
                b.id, b.error
            )));
        }
        let mut out: Vec<Instance> = self.list()?.into_iter().map(|e| e.instance).collect();
        for dir in subdirs(&self.data.trash())? {
            let entry = read_trash_entry(&dir)
                .ok_or_else(|| crate::space::unreadable(&format!("корзина, {}", dir.display())))?;
            out.push(entry.instance);
        }
        Ok(out)
    }

    /// Имя записи в корзине → название сборки.
    pub(crate) fn trash_names(&self) -> std::collections::HashMap<String, String> {
        subdirs(&self.data.trash())
            .unwrap_or_default()
            .iter()
            .filter_map(|dir| read_trash_entry(dir))
            .map(|e| (e.trash_id, e.instance.name))
            .collect()
    }

    /// Содержимое корзины; заодно удаляет то, что пролежало дольше `days` дней.
    pub fn trash_list(&self, days: u64) -> Result<Vec<TrashEntry>> {
        self.purge_expired(days)?;
        let mut out = Vec::new();
        for dir in subdirs(&self.data.trash())? {
            if let Some(mut entry) = read_trash_entry(&dir) {
                entry.size = dir_size(&dir);
                out.push(entry);
            }
        }
        out.sort_by_key(|e| std::cmp::Reverse(e.deleted_at));
        Ok(out)
    }

    /// Вернуть из корзины. Если имя папки за это время заняли — берём свободное.
    pub fn restore(&self, trash_id: &str) -> Result<Instance> {
        let dir = self.data.trash().join(trash_id);
        let entry = read_trash_entry(&dir).ok_or_else(|| Error::BuildNotFound(trash_id.into()))?;
        let id = self.free_id(&entry.instance.id)?;
        let target = self.data.instance(&id);
        std::fs::create_dir_all(self.data.instances()).at(&self.data.instances())?;
        std::fs::rename(&dir, &target).at(&dir)?;
        let _ = std::fs::remove_file(target.join(TRASH_META));
        let instance = Instance {
            id,
            ..entry.instance
        };
        write_meta(&target, &instance)?;
        Ok(instance)
    }

    /// Удалить из корзины насовсем.
    pub fn purge(&self, trash_id: &str) -> Result<()> {
        // Только имя папки, без путей: из окна не должно прийти «../».
        if trash_id.contains(['/', '\\']) || trash_id.contains("..") {
            return Err(Error::BuildNotFound(trash_id.into()));
        }
        let dir = self.data.trash().join(trash_id);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).at(&dir)?;
        }
        self.forget_snapshots(trash_id);
        Ok(())
    }

    /// Сборку удалили насовсем — её снапшоты больше не нужны (если такой
    /// сборки снова нет среди рабочих: имя могло достаться новой).
    fn forget_snapshots(&self, trash_id: &str) {
        let id = trash_id.rsplit_once("__").map_or(trash_id, |(id, _)| id);
        if !self.data.instance(id).exists() {
            let _ = crate::snapshots::remove_all(&self.data, id);
        }
    }

    pub fn purge_expired(&self, days: u64) -> Result<usize> {
        let limit = now().saturating_sub(days * 24 * 60 * 60);
        let mut removed = 0;
        for dir in subdirs(&self.data.trash())? {
            if let Some(entry) = read_trash_entry(&dir)
                && entry.deleted_at < limit
            {
                // Одна занятая папка не прячет всю корзину: удалится в другой раз.
                if let Err(e) = std::fs::remove_dir_all(&dir) {
                    tracing::warn!("{} не удалилась из корзины: {e}", dir.display());
                    continue;
                }
                self.forget_snapshots(&entry.trash_id);
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Упаковать в архив и убрать из рабочих сборок.
    pub fn archive(&self, id: &str) -> Result<()> {
        not_quick(id)?;
        let instance = self.get(id)?;
        let dir = self.data.instance(id);
        let archive = self.data.archive();
        std::fs::create_dir_all(&archive).at(&archive)?;

        let zip_path = archive.join(format!("{id}.zip"));
        let tmp = archive.join(format!("{id}.zip.tmp"));
        if let Err(e) = zip_build(&dir, &tmp) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        std::fs::rename(&tmp, &zip_path).at(&zip_path)?;
        if dir.join(COVER).exists() {
            let cover = archive.join(format!("{id}.png"));
            std::fs::copy(dir.join(COVER), &cover).at(&cover)?;
        }
        let size = std::fs::metadata(&zip_path).at(&zip_path)?.len();
        let meta = ArchiveMeta {
            instance,
            archived_at: now(),
            size,
        };
        crate::paths::write_atomic(
            &archive.join(format!("{id}.json")),
            &serde_json::to_vec_pretty(&meta).expect("сериализуется"),
        )?;
        std::fs::remove_dir_all(&dir).at(&dir)
    }

    /// Распаковать из архива обратно в рабочие сборки.
    pub fn unarchive(&self, id: &str) -> Result<Instance> {
        let archive = self.data.archive();
        let meta_path = archive.join(format!("{id}.json"));
        if !meta_path.exists() {
            return Err(Error::BuildNotFound(id.into()));
        }
        let meta = read_archive_meta(&meta_path)?;
        // Своё имя занимает только собственный архив — его и распаковываем.
        // Другое берём, лишь если такую папку за это время создали заново.
        let new_id = if self.data.instance(id).exists() {
            self.free_id(id)?
        } else {
            id.to_string()
        };
        let dir = self.data.instance(&new_id);
        let zip_path = archive.join(format!("{id}.zip"));
        // Не распаковалось (кончилось место) — не оставлять половину сборки:
        // архив цел, попробовать можно снова.
        if let Err(e) = unzip(&zip_path, &dir) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
        let instance = Instance {
            id: new_id,
            ..meta.instance
        };
        write_meta(&dir, &instance)?;
        // Не вышло — моды на месте, просто отдельными копиями.
        let home = crate::launch::home_dir(&self.data, &instance);
        if let Err(e) = crate::library::Library::new(&self.data).relink(&home) {
            tracing::warn!("моды из архива не связались с библиотекой: {e}");
        }
        for path in [zip_path, meta_path, archive.join(format!("{id}.png"))] {
            let _ = std::fs::remove_file(path);
        }
        Ok(instance)
    }

    /// Размер папки сборки на диске.
    pub fn size(&self, id: &str) -> Result<u64> {
        Ok(dir_size(&self.data.instance(id)))
    }

    /// Обложка: уже уменьшенная окном картинка PNG (256×256).
    pub fn set_cover(&self, id: &str, png: &[u8]) -> Result<()> {
        const MAX: usize = 2 * 1024 * 1024;
        if !png.starts_with(b"\x89PNG") || png.len() > MAX {
            return Err(Error::Other(
                "обложка должна быть картинкой PNG до 2 МБ".into(),
            ));
        }
        self.get(id)?;
        let path = self.data.instance(id).join(COVER);
        std::fs::write(&path, png).at(&path)
    }

    pub fn cover(&self, id: &str, state: State) -> Result<Option<Vec<u8>>> {
        let path = match state {
            State::Active => self.data.instance(id).join(COVER),
            State::Archived => self.data.archive().join(format!("{id}.png")),
        };
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).at(&path),
        }
    }

    pub fn remove_cover(&self, id: &str) -> Result<()> {
        let path = self.data.instance(id).join(COVER);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).at(&path),
        }
    }

    /// Группы: сохранённый порядок плюс те, что встречаются у сборок.
    pub fn groups(&self) -> Result<Vec<String>> {
        let mut groups = self.read_groups()?.groups;
        let used: BTreeSet<String> = self
            .list()?
            .into_iter()
            .filter_map(|e| e.instance.group)
            .collect();
        for g in used {
            if !groups.contains(&g) {
                groups.push(g);
            }
        }
        Ok(groups)
    }

    pub fn add_group(&self, name: &str) -> Result<()> {
        let name =
            clean_group(Some(name)).ok_or_else(|| Error::Other("пустое название группы".into()))?;
        self.remember_group(Some(&name))
    }

    /// Удалить группу: сборки остаются, просто без группы.
    pub fn delete_group(&self, name: &str) -> Result<()> {
        for entry in self.list()? {
            if entry.state == State::Active && entry.instance.group.as_deref() == Some(name) {
                self.update(
                    &entry.instance.id,
                    Patch {
                        group: Some(None),
                        ..Patch::default()
                    },
                )?;
            }
        }
        let mut file = self.read_groups()?;
        file.groups.retain(|g| g != name);
        self.write_groups(&file)
    }

    fn remember_group(&self, group: Option<&str>) -> Result<()> {
        let Some(group) = group else { return Ok(()) };
        let mut file = self.read_groups()?;
        if !file.groups.iter().any(|g| g == group) {
            file.groups.push(group.to_string());
            self.write_groups(&file)?;
        }
        Ok(())
    }

    fn read_groups(&self) -> Result<GroupsFile> {
        let path = self.data.root().join("groups.json");
        match crate::paths::read_safe(&path, "список групп") {
            // Испорченный список (он отложен рядом) — не беда: группы сборок
            // видны по самим сборкам, пропадут только пустые.
            Err(Error::Json { .. }) => Ok(GroupsFile::default()),
            other => Ok(other?.unwrap_or_default()),
        }
    }

    fn write_groups(&self, file: &GroupsFile) -> Result<()> {
        let path = self.data.root().join("groups.json");
        crate::paths::write_atomic(
            &path,
            &serde_json::to_vec_pretty(file).expect("сериализуется"),
        )
    }

    /// Свободное имя папки: `base`, `base-2`, `base-3`…
    fn free_id(&self, base: &str) -> Result<String> {
        for n in 1.. {
            let id = if n == 1 {
                base.to_string()
            } else {
                format!("{base}-{n}")
            };
            let taken = self.data.instance(&id).exists()
                || self.data.archive().join(format!("{id}.zip")).exists();
            if !taken {
                return Ok(id);
            }
        }
        unreachable!()
    }
}

fn read_meta(dir: &Path) -> Result<Option<Instance>> {
    let what = format!("описание сборки {}", dir.display());
    crate::paths::read_safe(&dir.join(META), &what)
}

fn write_meta(dir: &Path, instance: &Instance) -> Result<()> {
    crate::paths::write_safe(
        &dir.join(META),
        &serde_json::to_vec_pretty(instance).expect("сериализуется"),
    )
}

/// Запись о сборке в корзине. Она не читается или не успела появиться (свет
/// выключили между переездом папки и записью) — всё нужное есть в имени папки
/// и в описании самой сборки.
fn read_trash_entry(dir: &Path) -> Option<TrashEntry> {
    let written = std::fs::read(dir.join(TRASH_META)).ok();
    if let Some(entry) = written.and_then(|b| json(&b, "сборка в корзине").ok()) {
        return Some(entry);
    }
    let trash_id = dir.file_name()?.to_str()?.to_string();
    let deleted_at = trash_id.rsplit_once("__")?.1.parse().ok()?;
    let instance = read_meta(dir).ok()??;
    Some(TrashEntry {
        trash_id,
        instance,
        deleted_at,
        size: 0,
    })
}

/// Описание архивной сборки. Не читается — берём то, что лежит в самом архиве.
fn read_archive_meta(path: &Path) -> Result<ArchiveMeta> {
    let bytes = std::fs::read(path).at(path)?;
    let broken = match json(&bytes, "описание архивной сборки") {
        Ok(meta) => return Ok(meta),
        Err(e) => e,
    };
    let zip_path = path.with_extension("zip");
    let inside = || -> Option<ArchiveMeta> {
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&zip_path).ok()?).ok()?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut zip.by_name(META).ok()?, &mut bytes).ok()?;
        Some(ArchiveMeta {
            instance: json(&bytes, "описание сборки").ok()?,
            archived_at: 0,
            size: std::fs::metadata(&zip_path).ok()?.len(),
        })
    };
    inside().ok_or(broken)
}

fn subdirs(dir: &Path) -> Result<Vec<PathBuf>> {
    let read = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).at(dir),
    };
    let mut dirs: Vec<PathBuf> = read
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    dirs.sort();
    Ok(dirs)
}

fn files_with_ext(dir: &Path, ext: &str) -> Result<Vec<PathBuf>> {
    let read = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).at(dir),
    };
    Ok(read
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == ext))
        .collect())
}

fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 {
        return Err(Error::Other("название сборки — от 1 до 64 символов".into()));
    }
    Ok(name.to_string())
}

fn clean_group(group: Option<&str>) -> Option<String> {
    group
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(|g| g.chars().take(32).collect())
}

/// Имя папки из названия сборки: латиница, цифры и «-». Кириллица
/// переводится в латиницу («Выживание» → `vyzhivanie`).
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        let part = match c {
            'a'..='z' | '0'..='9' => {
                out.push(c);
                continue;
            }
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "g",
            'д' => "d",
            'е' | 'ё' | 'э' => "e",
            'ж' => "zh",
            'з' => "z",
            'и' => "i",
            'й' | 'ы' => "y",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' => "u",
            'ф' => "f",
            'х' => "h",
            'ц' => "ts",
            'ч' => "ch",
            'ш' => "sh",
            'щ' => "sch",
            'ю' => "yu",
            'я' => "ya",
            'ъ' | 'ь' => "",
            _ => "-",
        };
        out.push_str(part);
    }
    let mut slug = String::new();
    for part in out.split('-').filter(|p| !p.is_empty()) {
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(part);
    }
    let slug: String = slug.chars().take(40).collect();
    let slug = slug.trim_end_matches('-').to_string();
    if slug.is_empty() {
        "build".into()
    } else if !crate::mrpack::windows_name_ok(&slug) {
        // Папку «nul» или «con» Windows не создаст: это имена устройств.
        format!("{slug}-build")
    } else {
        slug
    }
}

pub(crate) fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in read.flatten() {
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(entry.path()),
                Ok(_) => total += entry.metadata().map_or(0, |m| m.len()),
                Err(_) => {}
            }
        }
    }
    total
}

pub(crate) fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).at(to)?;
    for entry in std::fs::read_dir(from).at(from)?.flatten() {
        let src = entry.path();
        let dst = to.join(entry.file_name());
        if entry.file_type().at(&src)?.is_dir() {
            copy_dir(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst).at(&dst)?;
        }
    }
    Ok(())
}

/// Даты файлов внутри архива сборки. Сам zip хранит их с точностью до двух
/// секунд, а по точной дате лаунчер узнаёт, что мод и снапшот не менялись.
const DATES: &str = ".majorlauncher-dates.json";

type Dates = BTreeMap<String, u64>;

/// Упаковать папку (копия мира для игрока).
pub(crate) fn zip_dir(dir: &Path, out: &Path) -> Result<()> {
    pack(dir, out, None)
}

/// Упаковать сборку в архив и убедиться, что из него всё читается: после
/// этого её папка удаляется.
fn zip_build(dir: &Path, out: &Path) -> Result<()> {
    pack(dir, out, Some(Dates::new()))?;
    let packed = read_zip(out)?;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).at(&d)? {
            let entry = entry.at(&d)?;
            let path = entry.path();
            if entry.file_type().at(&path)?.is_dir() {
                stack.push(path);
                continue;
            }
            let size = entry.metadata().at(&path)?.len();
            if packed.get(&inside_name(dir, &path)) != Some(&size) {
                return Err(Error::Other(format!(
                    "файл {} не попал в архив целиком — сборка осталась на месте",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

/// Прочитать архив целиком (заодно сверяются контрольные суммы): имя → размер.
fn read_zip(path: &Path) -> Result<HashMap<String, u64>> {
    let zip_err = |source| Error::Zip {
        path: path.to_path_buf(),
        source,
    };
    let file = std::fs::File::open(path).at(path)?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(zip_err)?;
    let mut out = HashMap::new();
    for i in 0..zip.len() {
        let mut e = zip.by_index(i).map_err(zip_err)?;
        let read = std::io::copy(&mut e, &mut std::io::sink()).at(path)?;
        out.insert(e.name().to_string(), read);
    }
    Ok(out)
}

/// Имя файла внутри архива: путь от папки сборки, через «/».
fn inside_name(dir: &Path, path: &Path) -> String {
    path.strip_prefix(dir)
        .expect("путь внутри папки сборки")
        .to_string_lossy()
        .replace('\\', "/")
}

/// `dates` — записать в архив ещё и точные даты файлов.
fn pack(dir: &Path, out: &Path, mut dates: Option<Dates>) -> Result<()> {
    let file = std::fs::File::create(out).at(out)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    let zip_err = |source| Error::Zip {
        path: out.to_path_buf(),
        source,
    };
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        // Не прочиталось имя — ошибка, а не молча пропущенный файл.
        for entry in std::fs::read_dir(&d).at(&d)? {
            let entry = entry.at(&d)?;
            let path = entry.path();
            let rel = inside_name(dir, &path);
            if entry.file_type().at(&path)?.is_dir() {
                zip.add_directory(format!("{rel}/"), options)
                    .map_err(zip_err)?;
                stack.push(path);
            } else {
                let mut src = std::fs::File::open(&path).at(&path)?;
                if let Some(dates) = &mut dates
                    && let Some(t) = src
                        .metadata()
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .and_then(|d| u64::try_from(d.as_nanos()).ok())
                {
                    dates.insert(rel.clone(), t);
                }
                zip.start_file(rel, options).map_err(zip_err)?;
                std::io::copy(&mut src, &mut zip).at(&path)?;
            }
        }
    }
    if let Some(dates) = &dates {
        zip.start_file(DATES, options).map_err(zip_err)?;
        let text = serde_json::to_vec(dates).expect("даты сериализуются");
        zip.write_all(&text).at(out)?;
    }
    let mut file = zip.finish().map_err(zip_err)?;
    file.flush().at(out)?;
    file.sync_all().at(out)
}

fn unzip(zip_path: &Path, to: &Path) -> Result<()> {
    let file = std::fs::File::open(zip_path).at(zip_path)?;
    let zip_err = |source| Error::Zip {
        path: zip_path.to_path_buf(),
        source,
    };
    let mut archive = zip::ZipArchive::new(file).map_err(zip_err)?;
    // Архивы, сделанные до 1.0.1, дат не хранят.
    let dates: Dates = archive
        .by_name(DATES)
        .ok()
        .and_then(|e| serde_json::from_reader(e).ok())
        .unwrap_or_default();
    std::fs::create_dir_all(to).at(to)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(zip_err)?;
        if entry.name() == DATES {
            continue;
        }
        let modified = dates.get(entry.name()).copied();
        // enclosed_name защищает от путей вида «../../» внутри архива.
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let out = to.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).at(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).at(parent)?;
        }
        let mut target = std::fs::File::create(&out).at(&out)?;
        std::io::copy(&mut entry, &mut target).at(&out)?;
        if let Some(t) = modified {
            // Не вышло — файл на месте, просто с новой датой.
            let _ = target.set_modified(UNIX_EPOCH + std::time::Duration::from_nanos(t));
        }
    }
    Ok(())
}

/// Отличить «поле не передано» от «передано null» (убрать из группы).
mod double_option {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Option::<T>::deserialize(d).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builds() -> (tempfile::TempDir, Builds) {
        let dir = tempfile::tempdir().unwrap();
        let builds = Builds::new(DataDir::new(dir.path()));
        (dir, builds)
    }

    #[test]
    fn slugs_are_latin_and_safe() {
        assert_eq!(slug("Выживание с друзьями"), "vyzhivanie-s-druzyami");
        assert_eq!(slug("Техно 1.20.1"), "tehno-1-20-1");
        assert_eq!(slug("   !!!   "), "build");
        assert_eq!(slug("Ёжик"), "ezhik");
        // Имена устройств Windows папкой не станут.
        let (_d, b) = builds();
        for name in ["Nul", "Con", "COM1"] {
            let i = b
                .create(name, "1.21.1", LoaderChoice::default(), None)
                .unwrap();
            assert!(b.data.instance(&i.id).join(META).is_file(), "{name}");
        }
    }

    #[test]
    fn create_update_and_unique_ids() {
        let (_d, b) = builds();
        let a = b
            .create(
                "Выживание",
                "1.21.1",
                LoaderChoice::default(),
                Some("Серверы"),
            )
            .unwrap();
        let a2 = b
            .create("Выживание", "1.21.1", LoaderChoice::default(), None)
            .unwrap();
        assert_eq!(a.id, "vyzhivanie");
        assert_eq!(a2.id, "vyzhivanie-2");
        assert!(
            b.create("  ", "1.21.1", LoaderChoice::default(), None)
                .is_err()
        );

        let u = b
            .update(
                &a.id,
                Patch {
                    name: Some("Новое имя".into()),
                    pinned: Some(true),
                    group: Some(None),
                    settings: Some(BuildSettings {
                        memory_mb: Some(3072),
                        jvm_args: Some("  ".into()),
                        own_servers: true,
                        ..Default::default()
                    }),
                    loader: Some(LoaderChoice {
                        loader: Loader::Fabric,
                        version: Some(" 0.16.10 ".into()),
                    }),
                },
            )
            .unwrap();
        assert_eq!(u.name, "Новое имя");
        assert_eq!(
            (u.loader, u.loader_version.as_deref()),
            (Loader::Fabric, Some("0.16.10"))
        );
        let no_version = Patch {
            loader: Some(LoaderChoice {
                loader: Loader::Forge,
                version: None,
            }),
            ..Default::default()
        };
        assert!(
            b.update(&a.id, no_version).is_err(),
            "Forge без версии не бывает"
        );
        assert_eq!(u.settings.memory_mb, Some(3072));
        // Пустые аргументы — значит «как в общих настройках».
        assert_eq!(u.settings.jvm_args, None);
        assert!(u.settings.own_servers && !u.settings.own_options);
        let too_much = Patch {
            settings: Some(BuildSettings {
                memory_mb: Some(100),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(b.update(&a.id, too_much).is_err());
        assert!(u.pinned);
        assert_eq!(u.group, None);
        assert_eq!(b.get(&a.id).unwrap(), u, "изменения сохранились");
        assert!(
            b.groups().unwrap().contains(&"Серверы".to_string()),
            "пустая группа осталась"
        );
        b.record_play(&a.id, 1000, 60).unwrap();
        b.record_play(&a.id, 2000, 30).unwrap();
        let played = b.get(&a.id).unwrap();
        assert_eq!((played.last_played, played.playtime), (Some(2000), 90));
        // Сборку удалили, пока шла игра, — не ошибка.
        b.record_play("net-takoi", 1, 1).unwrap();
    }

    #[test]
    fn trash_restore_and_purge() {
        let (_d, b) = builds();
        let a = b
            .create("Тест", "1.21.1", LoaderChoice::default(), None)
            .unwrap();
        std::fs::write(b.data.instance(&a.id).join("options.txt"), b"fov:90").unwrap();
        b.trash(&a.id).unwrap();
        assert!(b.list().unwrap().is_empty());

        let trash = b.trash_list(TRASH_DAYS).unwrap();
        assert_eq!(trash.len(), 1);
        let restored = b.restore(&trash[0].trash_id).unwrap();
        assert_eq!(restored.name, "Тест");
        let options = b.data.instance(&restored.id).join("options.txt");
        assert_eq!(
            std::fs::read(options).unwrap(),
            b"fov:90",
            "файлы вернулись"
        );

        b.trash(&restored.id).unwrap();
        let id = b.trash_list(TRASH_DAYS).unwrap()[0].trash_id.clone();
        assert!(b.purge("../escape").is_err(), "пути из окна не принимаются");
        b.purge(&id).unwrap();
        assert!(b.trash_list(TRASH_DAYS).unwrap().is_empty());
    }

    #[test]
    fn archive_round_trip() {
        let (_d, b) = builds();
        let a = b
            .create("Архив", "1.12.2", LoaderChoice::default(), None)
            .unwrap();
        let saves = b.data.instance(&a.id).join("saves").join("Мир");
        std::fs::create_dir_all(&saves).unwrap();
        let level = saves.join("level.dat");
        std::fs::write(&level, vec![7u8; 4096]).unwrap();
        // Точная дата, не кратная двум секундам: zip сам такую не сохранит.
        let date = UNIX_EPOCH + std::time::Duration::from_nanos(1_790_000_001_234_567_800);
        let f = std::fs::File::options().write(true).open(&level).unwrap();
        f.set_modified(date).unwrap();
        drop(f);

        b.archive(&a.id).unwrap();
        let list = b.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].state, State::Archived);
        assert!(list[0].archive_size.unwrap() < 4096, "сжалось");
        assert!(!b.data.instance(&a.id).exists());

        let back = b.unarchive(&a.id).unwrap();
        assert_eq!(back.id, a.id, "вернулась под своим именем");
        let level = b
            .data
            .instance(&back.id)
            .join("saves")
            .join("Мир")
            .join("level.dat");
        assert_eq!(std::fs::read(&level).unwrap(), vec![7u8; 4096]);
        let modified = std::fs::metadata(&level).unwrap().modified().unwrap();
        assert_eq!(modified, date, "дата та же до наносекунд");
        assert!(!b.data.instance(&back.id).join(DATES).exists());
        assert_eq!(b.list().unwrap()[0].state, State::Active);
    }

    /// Испорченный архив: сборка наполовину не появляется, архив остаётся.
    #[test]
    fn broken_archive_leaves_no_half_build() {
        let (_d, b) = builds();
        let a = b
            .create("Архив", "1.12.2", LoaderChoice::default(), None)
            .unwrap();
        let big: Vec<u8> = (0..200_000u32).flat_map(|i| i.to_le_bytes()).collect();
        std::fs::write(b.data.instance(&a.id).join("world.bin"), big).unwrap();
        b.archive(&a.id).unwrap();
        let zip = b.data.archive().join(format!("{}.zip", a.id));
        let mut bytes = std::fs::read(&zip).unwrap();
        let middle = bytes.len() / 2;
        for x in &mut bytes[middle..middle + 64] {
            *x ^= 0x5a;
        }
        std::fs::write(&zip, bytes).unwrap();
        assert!(read_zip(&zip).is_err(), "проверка видит порчу");
        assert!(b.unarchive(&a.id).is_err());
        assert!(!b.data.instance(&a.id).exists());
        assert!(zip.exists());
    }

    /// Одно испорченное описание не прячет остальные сборки.
    #[test]
    fn broken_build_does_not_hide_others() {
        let (_d, b) = builds();
        let make = |name: &str| {
            b.create(name, "1.21.1", LoaderChoice::default(), None)
                .unwrap()
                .id
        };
        let (a, c) = (make("A"), make("C"));
        let meta = |id: &str| b.data.instance(id).join(META);
        let ids = || -> Vec<String> {
            b.list()
                .unwrap()
                .into_iter()
                .map(|e| e.instance.id)
                .collect()
        };

        // Пустой файл после отключения света — сборка возвращается из копии.
        std::fs::write(meta(&a), b"").unwrap();
        assert_eq!(ids(), [a.clone(), c.clone()]);
        assert!(b.broken().unwrap().is_empty());

        // Испорчена и копия — остальные видны, а эта названа вместе с причиной.
        std::fs::write(meta(&a), b"").unwrap();
        std::fs::write(b.data.instance(&a).join(".majorlauncher.json.bak"), b"{").unwrap();
        assert_eq!(ids(), [c.as_str()]);
        let broken = b.broken().unwrap();
        assert_eq!((broken.len(), broken[0].id.as_str()), (1, a.as_str()));
        assert!(!broken[0].archived && broken[0].error.contains("описание сборки"));
        b.groups().unwrap();

        // Испорченный список групп — тоже не помеха.
        std::fs::write(b.data.root().join("groups.json"), b"{").unwrap();
        assert!(b.groups().unwrap().is_empty());
        b.add_group("Серверы").unwrap();
        assert_eq!(b.groups().unwrap(), ["Серверы"]);
        // И испорченная библиотека не мешает создать сборку.
        std::fs::create_dir_all(b.data.root().join("library")).unwrap();
        std::fs::write(b.data.root().join("library/library.json"), b"{").unwrap();
        let d = make("D");
        assert_eq!(ids(), [c, d]);
    }

    #[test]
    fn broken_trash_and_archive_records_are_rebuilt() {
        let (_d, b) = builds();
        let make = |name: &str| {
            b.create(name, "1.21.1", LoaderChoice::default(), None)
                .unwrap()
                .id
        };
        let (gone, whole) = (make("Удалённая"), make("Вторая"));
        b.trash(&gone).unwrap();
        b.trash(&whole).unwrap();
        for dir in subdirs(&b.data.trash()).unwrap() {
            if dir.to_string_lossy().contains(&gone) {
                std::fs::write(dir.join(TRASH_META), b"").unwrap();
            }
        }
        let trash = b.trash_list(TRASH_DAYS).unwrap();
        assert_eq!(trash.len(), 2);
        let entry = trash.iter().find(|t| t.instance.id == gone).unwrap();
        assert!(entry.deleted_at > 1_700_000_000, "дата — из имени папки");
        assert_eq!(b.restore(&entry.trash_id).unwrap().name, "Удалённая");

        b.archive(&gone).unwrap();
        let record = b.data.archive().join(format!("{gone}.json"));
        std::fs::write(&record, b"").unwrap();
        let list = b.list().unwrap();
        assert_eq!(list[0].instance.name, "Удалённая");
        assert!(list[0].archive_size.unwrap() > 0);
        assert_eq!(b.unarchive(&gone).unwrap().name, "Удалённая");

        // Нет и самого архива — сборка названа среди испорченных.
        std::fs::write(b.data.archive().join("lost.json"), b"{").unwrap();
        let broken = b.broken().unwrap();
        assert_eq!((broken[0].id.as_str(), broken[0].archived), ("lost", true));
        assert_eq!(b.list().unwrap().len(), 1);
    }

    #[test]
    fn duplicate_and_adopt() {
        let (_d, b) = builds();
        let a = b
            .create("Сборка", "1.21.1", LoaderChoice::default(), None)
            .unwrap();
        let c = b.duplicate(&a.id).unwrap();
        assert_eq!(c.name, "Сборка (копия)");
        assert_ne!(c.id, a.id);

        // Папка от mlcli без описания: подхватывается, если версия скачана.
        std::fs::create_dir_all(b.data.instance("26.3")).unwrap();
        std::fs::create_dir_all(b.data.version_dir("26.3")).unwrap();
        std::fs::write(b.data.version_json("26.3"), b"{}").unwrap();
        std::fs::create_dir_all(b.data.instance("unknown")).unwrap();
        let ids: Vec<String> = b
            .list()
            .unwrap()
            .into_iter()
            .map(|e| e.instance.id)
            .collect();
        assert!(ids.contains(&"26.3".to_string()));
        assert!(!ids.contains(&"unknown".to_string()));
    }
}
