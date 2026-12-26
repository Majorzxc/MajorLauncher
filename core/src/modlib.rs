//! Библиотека модов (раздел 5.4 ТЗ): все моды игрока — и из библиотеки, и
//! свои файлы в сборках, — где каждый стоит, какие пустуют.
//!
//! Мод из библиотеки лежит в сборке жёсткой ссылкой: «стоит в сборке» — это
//! файл с тем же именем, размером и датой. Свои файлы (не из каталога)
//! узнаются по имени и размеру; в другую сборку они добавляются той же
//! жёсткой ссылкой, без копии.
//!
//! Мод из каталога, который давно не нужен ни одной сборке, убирается сам
//! ([`sweep`]). Сборки в архиве и корзине — тоже сборки: их моды нужны.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::builds::{Builds, Place, State};
use crate::content::{self, Folder};
use crate::error::{Error, IoContext, Result};
use crate::library::{Item, Library, Source, is_same};
use crate::modmeta::ModLoader;
use crate::mods::Describer;
use crate::paths::DataDir;

/// Где стоит мод.
#[derive(Debug, Clone, Serialize)]
pub struct Use {
    pub build: String,
    pub name: String,
    pub enabled: bool,
}

/// Мод нужен сборке, которой нет среди рабочих.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stored {
    pub name: String,
    pub place: Place,
}

#[derive(Debug, Clone, Serialize)]
pub struct LibMod {
    /// Как окно называет мод в действиях: `lib:<файл>` или `own:<сборка>/<файл>`.
    pub key: String,
    pub file: String,
    pub title: String,
    pub version: String,
    pub size: u64,
    pub in_library: bool,
    pub source: Option<Source>,
    pub icon_url: Option<String>,
    pub loaders: Vec<ModLoader>,
    pub builds: Vec<Use>,
    /// Сборки в архиве и корзине, где он тоже лежит.
    pub stored: Vec<Stored>,
    /// С какого времени не нужен ни одной сборке (секунды с 1970 года).
    pub idle_since: Option<u64>,
}

impl LibMod {
    /// Лежит в библиотеке и не нужен ни одной сборке.
    fn unused(&self) -> bool {
        self.in_library && self.builds.is_empty() && self.stored.is_empty()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ModLibrary {
    pub mods: Vec<LibMod>,
    /// Сколько занимают все моды (каждый файл один раз).
    pub total: u64,
    /// Сколько занимают пустующие моды библиотеки.
    pub unused: u64,
    /// Часть сборок не прочиталась: какие моды лишние, точно не известно.
    pub problem: Option<String>,
}

enum Parsed {
    Library(String),
    Own { build: String, file: String },
}

fn parse(key: &str) -> Result<Parsed> {
    if let Some(file) = key.strip_prefix("lib:") {
        return Ok(Parsed::Library(file.to_string()));
    }
    if let Some(rest) = key.strip_prefix("own:")
        && let Some((build, file)) = rest.split_once('/')
    {
        return Ok(Parsed::Own {
            build: build.to_string(),
            file: file.to_string(),
        });
    }
    Err(Error::Other(format!("непонятный мод «{key}»")))
}

fn plain(file: &str) -> &str {
    file.trim_end_matches(".disabled")
}

/// Файлы библиотеки, которые лежат в архивных, удалённых в корзину и
/// испорченных сборках. Что-то не прочиталось — ошибка: судить о ненужных
/// модах тогда нельзя.
fn stored(
    data: &DataDir,
    library: &HashMap<String, std::fs::Metadata>,
) -> Result<HashMap<String, Vec<Stored>>> {
    let mut out: HashMap<String, Vec<Stored>> = HashMap::new();
    for shelf in Builds::new(data.clone()).shelves()? {
        let mut here: HashSet<String> = HashSet::new();
        if shelf.place == Place::Archive {
            here.extend(
                archived_mods(&shelf.path)?
                    .into_iter()
                    .filter(|(name, size)| library.get(name).is_some_and(|m| m.len() == *size))
                    .map(|(name, _)| name),
            );
        } else {
            // У версий до 1.6 папка игры — `.minecraft`.
            for home in [shelf.path.clone(), shelf.path.join(".minecraft")] {
                for f in content::files(&home, Folder::Mods)? {
                    let path = home.join(Folder::Mods.dir()).join(&f.file);
                    let name = plain(&f.file);
                    if library.get(name).is_some_and(|m| is_same(m, &path)) {
                        here.insert(name.to_string());
                    }
                }
            }
        }
        for name in here {
            out.entry(name).or_default().push(Stored {
                name: shelf.name.clone(),
                place: shelf.place,
            });
        }
    }
    Ok(out)
}

/// Имена и размеры модов внутри архива сборки.
fn archived_mods(zip_path: &Path) -> Result<Vec<(String, u64)>> {
    let zip_err = |source| Error::Zip {
        path: zip_path.to_path_buf(),
        source,
    };
    let file = std::fs::File::open(zip_path).at(zip_path)?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(zip_err)?;
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let e = zip.by_index_raw(i).map_err(zip_err)?;
        let parts: Vec<&str> = e.name().split('/').collect();
        if let [.., "mods", file] = parts.as_slice()
            && plain(file).to_lowercase().ends_with(".jar")
        {
            out.push((plain(file).to_string(), e.size()));
        }
    }
    Ok(out)
}

/// Свой файл в сборках: имя, размер, путь к первому и где стоит.
type Own = (String, u64, PathBuf, Vec<Use>);

/// Кому какие моды нужны. Без чтения самих jar — быстро.
struct Usage {
    /// Моды библиотеки и их файлы на диске.
    items: Vec<Item>,
    files: HashMap<String, std::fs::Metadata>,
    /// Файл библиотеки → рабочие сборки и сборки не на виду.
    uses: HashMap<String, Vec<Use>>,
    stored: HashMap<String, Vec<Stored>>,
    own: Vec<Own>,
    problem: Option<String>,
}

fn usage(data: &DataDir) -> Result<Usage> {
    let lib = Library::new(data);
    let mut problem = None;
    let builds: Vec<_> = Builds::new(data.clone())
        .list()?
        .into_iter()
        .filter(|b| b.state == State::Active && !b.instance.quick)
        .map(|b| b.instance)
        .collect();
    let items: Vec<_> = lib
        .list()?
        .into_iter()
        .filter(|i| i.folder == Folder::Mods)
        .collect();
    let lib_meta: HashMap<String, std::fs::Metadata> = items
        .iter()
        .filter_map(|i| {
            std::fs::metadata(lib.store_path(Folder::Mods, &i.file))
                .ok()
                .map(|m| (i.file.clone(), m))
        })
        .collect();

    let mut uses: HashMap<String, Vec<Use>> = HashMap::new();
    // Свои файлы: (имя, размер) → где стоят и путь к первому.
    let mut own: Vec<Own> = Vec::new();
    for b in &builds {
        let read = Builds::new(data.clone())
            .game_dir(&b.id)
            .and_then(|dir| Ok((content::files(&dir, Folder::Mods)?, dir)));
        let (files, dir) = match read {
            Ok(r) => r,
            Err(e) => {
                problem = Some(format!("«{}»: {e}", b.name));
                continue;
            }
        };
        for f in files.into_iter().filter(|f| !f.is_dir) {
            let path = dir.join(Folder::Mods.dir()).join(&f.file);
            let name = plain(&f.file).to_string();
            let here = Use {
                build: b.id.clone(),
                name: b.name.clone(),
                enabled: f.enabled,
            };
            if lib_meta.get(&name).is_some_and(|m| is_same(m, &path)) {
                uses.entry(name).or_default().push(here);
            } else if let Some(o) = own.iter_mut().find(|o| o.0 == name && o.1 == f.size) {
                o.3.push(here);
            } else {
                own.push((name, f.size, path, vec![here]));
            }
        }
    }

    let stored = stored(data, &lib_meta).unwrap_or_else(|e| {
        problem = Some(e.to_string());
        HashMap::new()
    });
    Ok(Usage {
        items,
        files: lib_meta,
        uses,
        stored,
        own,
        problem,
    })
}

/// Все моды игрока: библиотека и свои файлы в сборках.
pub fn list(data: &DataDir) -> Result<ModLibrary> {
    let lib = Library::new(data);
    let Usage {
        items,
        files: lib_meta,
        mut uses,
        stored: mut shelved,
        own,
        problem,
    } = usage(data)?;

    let mut describer = Describer::new(data);
    let mut mods = Vec::new();
    let mut describe = |path: &Path, fallback: &str| {
        let (title, version, icon, loaders) = match describer.describe(path) {
            Some((_, meta, known)) => {
                let first = meta.mods.first();
                (
                    known
                        .as_ref()
                        .map(|k| k.title.clone())
                        .or_else(|| first.map(|m| m.name.clone())),
                    known
                        .as_ref()
                        .map(|k| k.version_number.clone())
                        .or_else(|| first.map(|m| m.version.clone())),
                    known.and_then(|k| k.icon_url),
                    meta.loaders,
                )
            }
            None => (None, None, None, Vec::new()),
        };
        (
            title.unwrap_or_else(|| fallback.trim_end_matches(".jar").to_string()),
            version.unwrap_or_default(),
            icon,
            loaders,
        )
    };
    for i in &items {
        let path = lib.store_path(Folder::Mods, &i.file);
        if !path.exists() {
            continue;
        }
        let (title, version, icon_url, loaders) = describe(&path, &i.file);
        mods.push(LibMod {
            key: format!("lib:{}", i.file),
            file: i.file.clone(),
            title: i.source.as_ref().map_or(title, |s| s.title.clone()),
            version,
            size: lib_meta.get(&i.file).map_or(i.size, |m| m.len()),
            in_library: true,
            source: i.source.clone(),
            icon_url,
            loaders,
            builds: uses.remove(&i.file).unwrap_or_default(),
            stored: shelved.remove(&i.file).unwrap_or_default(),
            idle_since: i.idle_since,
        });
    }
    for (name, size, path, builds) in own {
        let (title, version, icon_url, loaders) = describe(&path, &name);
        mods.push(LibMod {
            key: format!(
                "own:{}/{}",
                builds[0].build,
                path.file_name()
                    .map_or(name.clone(), |n| n.to_string_lossy().into_owned())
            ),
            file: name,
            title,
            version,
            size,
            in_library: false,
            source: None,
            icon_url,
            loaders,
            builds,
            stored: Vec::new(),
            idle_since: None,
        });
    }
    describer.save()?;
    mods.sort_by_key(|m| m.title.to_lowercase());
    let total = mods.iter().map(|m| m.size).sum();
    let unused = mods.iter().filter(|m| m.unused()).map(|m| m.size).sum();
    Ok(ModLibrary {
        mods,
        total,
        unused,
        problem,
    })
}

/// Что убрано из библиотеки.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Swept {
    pub count: usize,
    pub bytes: u64,
    /// Моды, которые переписала другая программа ([`split_changed`]).
    pub changed: Vec<String>,
}

/// Моды из каталога, которые переписала другая программа. Файл у сборок
/// общий, и вместе с одной сборкой изменились все. Каждой сборке достаётся
/// своя копия (дальше они друг друга не портят), а из библиотеки такой файл
/// уходит: новые сборки получат настоящий. Во вкладке «Моды» он отмечен как
/// изменённый, там же «Скачать заново». Возвращает названия модов.
fn split_changed(data: &DataDir) -> Result<Vec<String>> {
    let lib = Library::new(data);
    let hashes = crate::verify::VerifyCache::load(data.verified());
    let builds = Builds::new(data.clone());
    let mut dirs = Vec::new();
    for b in builds.list()? {
        if b.state == State::Active {
            dirs.push(builds.game_dir(&b.instance.id)?.join(Folder::Mods.dir()));
        }
    }
    let mut changed = Vec::new();
    for item in lib.list()? {
        let Some(source) = item.source.filter(|s| !s.sha1.is_empty()) else {
            continue;
        };
        let path = lib.store_path(Folder::Mods, &item.file);
        if item.folder != Folder::Mods || !path.exists() {
            continue;
        }
        if hashes.sha1(&path)?.eq_ignore_ascii_case(&source.sha1) {
            continue;
        }
        let meta = std::fs::metadata(&path).at(&path)?;
        for dir in &dirs {
            for name in [item.file.clone(), format!("{}.disabled", item.file)] {
                let here = dir.join(name);
                if is_same(&meta, &here) {
                    own_copy(&here)?;
                }
            }
        }
        std::fs::remove_file(&path).at(&path)?;
        changed.push(source.title);
    }
    hashes.save()?;
    Ok(changed)
}

/// Заменить жёсткую ссылку отдельной копией того же файла.
fn own_copy(path: &Path) -> Result<()> {
    if crate::relocate::links(path).is_some_and(|n| n <= 1) {
        return Ok(());
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::copy(path, &tmp).at(path)?;
    std::fs::rename(&tmp, path)
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
        .at(path)
}

/// Уборка библиотеки: моды из каталога, которые не нужны ни одной сборке
/// дольше `days` дней, удаляются (0 — не удалять), а файлы оборванных установок
/// записываются в библиотеку. Ничего другого в это время идти не должно
/// ([`crate::busy::alone`]): ставящийся мод ещё не лежит ни в одной сборке.
pub fn sweep(data: &DataDir, days: u32) -> Result<Swept> {
    let lib = Library::new(data);
    let lost = lib.lost_mods()?;
    if !lost.is_empty() {
        let mut describer = Describer::new(data);
        let items = lost.iter().filter_map(|path| {
            let (sha1, _, known) = describer.describe(path)?;
            Some(Item {
                folder: Folder::Mods,
                file: path.file_name()?.to_str()?.to_string(),
                size: std::fs::metadata(path).ok()?.len(),
                added: crate::builds::now(),
                all_builds: false,
                except: Vec::new(),
                builds: Vec::new(),
                source: known.map(|k| Source {
                    project_id: k.project_id,
                    version_id: k.version_id,
                    title: k.title,
                    version_number: k.version_number,
                    sha1,
                }),
                idle_since: None,
            })
        });
        lib.tidy_mods(|_| true, items.collect(), 0)?;
    }
    // Файл держит игра — отделится в следующий раз.
    let changed = split_changed(data).unwrap_or_else(|e| {
        tracing::warn!("изменённые моды не отделены: {e}");
        Vec::new()
    });
    let now = usage(data)?;
    if let Some(p) = now.problem {
        return Err(Error::Other(format!(
            "не все сборки прочитались, ненужные моды не удалялись: {p}"
        )));
    }
    let needed = |f: &str| now.uses.contains_key(f) || now.stored.contains_key(f);
    let gone = lib.tidy_mods(needed, Vec::new(), days)?;
    Ok(Swept {
        count: gone.len(),
        bytes: gone.iter().map(|i| i.size).sum(),
        changed,
    })
}

/// Добавить моды в сборку (жёсткой ссылкой). Возвращает, сколько добавлено;
/// уже стоящие пропускаются.
pub fn add_to_build(data: &DataDir, keys: &[String], build: &str) -> Result<usize> {
    let builds = Builds::new(data.clone());
    let target = builds.game_dir(build)?;
    let mods_dir = target.join(Folder::Mods.dir());
    std::fs::create_dir_all(&mods_dir).at(&mods_dir)?;
    let lib = Library::new(data);
    let mut added = 0;
    for key in keys {
        let from = match parse(key)? {
            Parsed::Library(file) => lib.store_path(Folder::Mods, &file),
            Parsed::Own { build, file } => {
                content::inside(&builds.game_dir(&build)?, Folder::Mods, &file)?
            }
        };
        let name = from
            .file_name()
            .map(|n| plain(&n.to_string_lossy()).to_string())
            .ok_or_else(|| Error::Other("непонятное имя файла".into()))?;
        let to = mods_dir.join(&name);
        if to.exists() || mods_dir.join(format!("{name}.disabled")).exists() {
            continue;
        }
        if std::fs::hard_link(&from, &to).is_err() {
            std::fs::copy(&from, &to).at(&to)?;
        }
        added += 1;
    }
    Ok(added)
}

/// Моды из каталога, которые не нужны ни одной сборке, — их уберёт
/// [`remove_unused`] без списка. Сами файлы не читаются.
pub(crate) fn unused(data: &DataDir) -> Result<Vec<Item>> {
    let now = usage(data)?;
    if let Some(p) = now.problem {
        return Err(crate::space::unreadable(&p));
    }
    let needed = |f: &str| now.uses.contains_key(f) || now.stored.contains_key(f);
    Ok(now
        .items
        .into_iter()
        .filter(|i| i.source.is_some() && now.files.contains_key(&i.file) && !needed(&i.file))
        .collect())
}

/// Удалить из библиотеки моды, которые не нужны ни одной сборке. `only` —
/// только эти; иначе все пустующие из каталога — свои файлы удаляются, только
/// если игрок выбрал их сам. Возвращает освобождённое место.
pub fn remove_unused(data: &DataDir, only: Option<&[String]>) -> Result<u64> {
    let all = list(data)?;
    if let Some(p) = all.problem {
        return Err(Error::Other(format!(
            "не все сборки прочитались, поэтому неясно, какие моды лишние: {p}"
        )));
    }
    let lib = Library::new(data);
    let mut freed = 0;
    for m in all.mods {
        let chosen = match only {
            Some(keys) => keys.contains(&m.key),
            None => m.source.is_some(),
        };
        if !m.unused() || !chosen {
            continue;
        }
        lib.forget(Folder::Mods, &m.file)?;
        freed += m.size;
    }
    Ok(freed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builds::LoaderChoice;
    use crate::loaders::Loader;

    #[test]
    fn finds_uses_and_unused() {
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path().join("data"));
        let builds = Builds::new(data.clone());
        let fabric = || LoaderChoice {
            loader: Loader::Fabric,
            version: Some("0.16.10".into()),
        };
        let a = builds.create("A", "1.21.1", fabric(), None).unwrap();
        let b = builds.create("B", "1.21.1", fabric(), None).unwrap();
        let lib = Library::new(&data);
        let store = |file: &str, body: &str| {
            let p = lib.store_path(Folder::Mods, file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, body).unwrap();
            let source = Source {
                project_id: "p".into(),
                version_id: file.into(),
                title: file.into(),
                version_number: "1".into(),
                sha1: String::new(),
            };
            lib.register(Folder::Mods, vec![(file.into(), source)])
                .unwrap();
        };
        store("used.jar", "used");
        store("idle.jar", "idle-file");
        let dir_a = builds.game_dir(&a.id).unwrap();
        lib.link(Folder::Mods, "used.jar", &dir_a).unwrap();
        std::fs::write(dir_a.join("mods/mine.jar"), "свой").unwrap();

        let l = list(&data).unwrap();
        let used = l.mods.iter().find(|m| m.file == "used.jar").unwrap();
        assert_eq!(used.builds.len(), 1);
        let idle = l.mods.iter().find(|m| m.file == "idle.jar").unwrap();
        assert!(idle.builds.is_empty());
        assert_eq!(l.unused, idle.size);
        let mine = l.mods.iter().find(|m| m.file == "mine.jar").unwrap();
        assert!(!mine.in_library);

        // Свой файл и мод из библиотеки — в сборку B.
        let n = add_to_build(&data, &[mine.key.clone(), idle.key.clone()], &b.id).unwrap();
        assert_eq!(n, 2);
        let again = add_to_build(&data, std::slice::from_ref(&idle.key), &b.id).unwrap();
        assert_eq!(again, 0, "уже стоит");
        let l = list(&data).unwrap();
        assert_eq!(l.unused, 0);
        let mine = l.mods.iter().find(|m| m.file == "mine.jar").unwrap();
        assert_eq!(mine.builds.len(), 2, "одна запись на обе сборки");

        // Пустующий удаляется, используемый — нет.
        std::fs::remove_file(builds.game_dir(&b.id).unwrap().join("mods/idle.jar")).unwrap();
        assert_eq!(
            remove_unused(&data, None).unwrap(),
            "idle-file".len() as u64
        );
        assert!(!lib.store_path(Folder::Mods, "idle.jar").exists());
        assert!(lib.store_path(Folder::Mods, "used.jar").exists());
        assert!(parse("../x").is_err());
    }

    const DAY: u64 = 24 * 60 * 60;

    /// Папка данных с библиотекой: мод кладётся в неё и ссылкой в сборку.
    struct Sandbox {
        _root: tempfile::TempDir,
        data: DataDir,
        builds: Builds,
        lib: Library,
    }

    impl Sandbox {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let data = DataDir::new(root.path().join("data"));
            Self {
                builds: Builds::new(data.clone()),
                lib: Library::new(&data),
                data,
                _root: root,
            }
        }

        fn build(&self, name: &str) -> String {
            let loader = LoaderChoice {
                loader: Loader::NeoForge,
                version: Some("26.1.2.130".into()),
            };
            self.builds.create(name, "26.1.2", loader, None).unwrap().id
        }

        /// Мод из каталога — в библиотеку и в сборку.
        fn put(&self, build: &str, file: &str) {
            self.store(file);
            let source = Source {
                project_id: file.into(),
                version_id: file.into(),
                title: file.into(),
                version_number: "1".into(),
                sha1: String::new(),
            };
            self.lib
                .register(Folder::Mods, vec![(file.into(), source)])
                .unwrap();
            self.lib
                .link(Folder::Mods, file, &self.data.instance(build))
                .unwrap();
        }

        /// Файл в папке библиотеки; лежит давно, как настоящий.
        fn store(&self, file: &str) {
            let p = self.lib.store_path(Folder::Mods, file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, format!("код мода {file}")).unwrap();
            let old = std::time::SystemTime::now() - std::time::Duration::from_secs(DAY);
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(old).unwrap();
        }

        fn exists(&self, file: &str) -> bool {
            self.lib.store_path(Folder::Mods, file).exists()
        }

        fn unused(&self) -> Vec<String> {
            let l = list(&self.data).unwrap();
            assert_eq!(l.problem, None);
            l.mods
                .iter()
                .filter(|m| m.unused())
                .map(|m| m.file.clone())
                .collect()
        }

        /// Как будто мод стал ненужным `days` дней назад.
        fn age(&self, days: u64) {
            let path = self.data.root().join("library/library.json");
            let mut v: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            for i in v["items"].as_array_mut().unwrap() {
                if let Some(t) = i["idle_since"].as_u64() {
                    i["idle_since"] = (t - days * DAY).into();
                }
            }
            std::fs::write(&path, v.to_string()).unwrap();
        }
    }

    /// Ошибка 2.6: программа переписала мод в одной сборке — изменился он
    /// всюду. Дальше сборки не связаны, а библиотека не раздаёт подделку.
    #[test]
    fn mod_changed_by_another_program_is_split() {
        let x = Sandbox::new();
        let (a, b) = (x.build("A"), x.build("B"));
        let file = "shared.jar";
        x.store(file);
        let path = x.lib.store_path(Folder::Mods, file);
        let source = Source {
            project_id: "p".into(),
            version_id: "v".into(),
            title: "Общий мод".into(),
            version_number: "1".into(),
            sha1: crate::verify::sha1_file(&path).unwrap(),
        };
        x.lib
            .register(Folder::Mods, vec![(file.into(), source)])
            .unwrap();
        for id in [&a, &b] {
            x.lib
                .link(Folder::Mods, file, &x.data.instance(id))
                .unwrap();
        }
        assert!(sweep(&x.data, 30).unwrap().changed.is_empty(), "цел");
        assert!(x.exists(file));

        let at = |id: &str| x.data.instance(id).join("mods").join(file);
        std::fs::write(at(&a), "чужой код").unwrap();
        assert_eq!(std::fs::read_to_string(at(&b)).unwrap(), "чужой код");
        assert_eq!(sweep(&x.data, 30).unwrap().changed, ["Общий мод"]);
        assert!(!x.exists(file), "новым сборкам подделка не достанется");
        assert_eq!(crate::relocate::links(&at(&a)), Some(1));
        assert_eq!(crate::relocate::links(&at(&b)), Some(1));
        std::fs::write(at(&a), "ещё раз").unwrap();
        assert_eq!(std::fs::read_to_string(at(&b)).unwrap(), "чужой код");
        // Запись о нём осталась: по ней мод узнаётся как изменённый.
        assert_eq!(x.lib.list().unwrap().len(), 1);
        assert!(sweep(&x.data, 30).unwrap().changed.is_empty());
    }

    /// Моды-сироты (замечание автора 25.12.2026): старая версия после
    /// обновления убирается сама, но не сразу; нужные и свои — никогда.
    #[test]
    fn unused_catalog_mods_go_after_a_month() {
        let x = Sandbox::new();
        let a = x.build("A");
        for f in ["old-1.jar", "new-2.jar", "back.jar"] {
            x.put(&a, f);
        }
        let mods = x.data.instance(&a).join("mods");
        std::fs::write(mods.join("mine.jar"), "свой файл").unwrap();
        // Обновили один мод, убрали другой и свой файл.
        crate::mods::remove(&x.data, &a, "old-1.jar").unwrap();
        crate::mods::remove(&x.data, &a, "back.jar").unwrap();
        crate::mods::remove(&x.data, &a, "mine.jar").unwrap();
        assert_eq!(x.unused().len(), 3);

        assert_eq!(
            sweep(&x.data, 30).unwrap(),
            Swept::default(),
            "срок не вышел"
        );
        x.age(29);
        assert_eq!(sweep(&x.data, 30).unwrap().count, 0);
        // Мод вернули в сборку — отсчёт сброшен.
        x.lib
            .link(Folder::Mods, "back.jar", &x.data.instance(&a))
            .unwrap();
        sweep(&x.data, 30).unwrap();
        x.age(2);
        assert_eq!(sweep(&x.data, 0).unwrap().count, 0, "0 — не удалять");
        let swept = sweep(&x.data, 30).unwrap();
        assert_eq!((swept.count, swept.bytes > 0), (1, true));
        assert!(!x.exists("old-1.jar"));
        assert!(x.exists("new-2.jar") && x.exists("back.jar"));
        assert!(x.exists("mine.jar"), "свой файл скачать снова неоткуда");
        // И кнопка «Удалить неиспользуемые» свои файлы не трогает.
        assert_eq!(remove_unused(&x.data, None).unwrap(), 0);
        assert!(x.exists("mine.jar"));
        let key = ["lib:mine.jar".to_string()];
        assert!(
            remove_unused(&x.data, Some(&key)).unwrap() > 0,
            "выбран явно"
        );
    }

    /// Моды сборок в архиве, корзине и с испорченным описанием — нужны.
    #[test]
    fn archived_and_deleted_builds_keep_their_mods() {
        let x = Sandbox::new();
        let (a, b, c) = (x.build("Архив"), x.build("Корзина"), x.build("Битая"));
        x.put(&a, "a.jar");
        x.put(&b, "b.jar");
        x.put(&c, "c.jar");
        content::set_enabled(&x.data.instance(&a), Folder::Mods, "a.jar", false).unwrap();
        x.builds.archive(&a).unwrap();
        x.builds.trash(&b).unwrap();
        for f in [".majorlauncher.json", ".majorlauncher.json.bak"] {
            let _ = std::fs::write(x.data.instance(&c).join(f), "{ испорчено");
        }
        assert!(x.unused().is_empty(), "{:?}", x.unused());
        let l = list(&x.data).unwrap();
        let stored = |f: &str| l.mods.iter().find(|m| m.file == f).unwrap().stored.clone();
        assert_eq!(stored("a.jar")[0].place, Place::Archive);
        assert_eq!(stored("a.jar")[0].name, "Архив");
        assert_eq!(stored("b.jar")[0].place, Place::Trash);
        assert_eq!(stored("c.jar")[0].place, Place::Other);
        sweep(&x.data, 1).unwrap();
        assert_eq!(remove_unused(&x.data, None).unwrap(), 0);
        assert!(x.exists("a.jar") && x.exists("b.jar") && x.exists("c.jar"));

        // Удалили насовсем — теперь мод лишний.
        let id = x.builds.trash_list(30).unwrap()[0].trash_id.clone();
        x.builds.purge(&id).unwrap();
        assert_eq!(x.unused(), ["b.jar"]);
    }

    /// После архива мод — снова тот же файл, а не вторая копия на диске.
    #[test]
    fn unarchived_mods_are_the_library_files_again() {
        let x = Sandbox::new();
        let a = x.build("A");
        x.put(&a, "a.jar");
        x.put(&a, "off.jar");
        let dir = x.data.instance(&a);
        content::set_enabled(&dir, Folder::Mods, "off.jar", false).unwrap();
        // Свой файл с именем и размером мода из библиотеки, но другой внутри.
        x.store("twin.jar");
        let twin = std::fs::read_to_string(x.lib.store_path(Folder::Mods, "twin.jar")).unwrap();
        x.put(&a, "twin.jar");
        let here = dir.join("mods/twin.jar");
        std::fs::remove_file(&here).unwrap();
        std::fs::write(&here, "X".repeat(twin.len())).unwrap();

        x.builds.archive(&a).unwrap();
        x.builds.unarchive(&a).unwrap();
        let l = list(&x.data).unwrap();
        let find = |f: &str, lib: bool| l.mods.iter().find(|m| m.file == f && m.in_library == lib);
        assert_eq!(find("a.jar", true).unwrap().builds.len(), 1);
        assert!(find("a.jar", false).is_none(), "второй записи нет");
        let off = find("off.jar", true).unwrap();
        assert!(!off.builds[0].enabled, "выключенный остался выключенным");
        assert!(
            std::fs::read_to_string(&here).unwrap().starts_with("XXX"),
            "чужой файл не подменён"
        );
    }

    /// Установка оборвалась: файл есть, записи о нём нет.
    #[test]
    fn lost_files_are_found() {
        let x = Sandbox::new();
        x.store("lost.jar");
        x.store("half.jar.part");
        assert!(
            list(&x.data).unwrap().mods.is_empty(),
            "раньше их не было видно"
        );
        sweep(&x.data, 30).unwrap();
        let l = list(&x.data).unwrap();
        assert_eq!(l.mods.len(), 1);
        assert_eq!(l.mods[0].file, "lost.jar");
        assert!(l.mods[0].unused());
        x.age(400);
        sweep(&x.data, 30).unwrap();
        assert!(x.exists("lost.jar"), "каталог его не знает — считаем своим");
    }

    /// Архив не читается — неизвестно, чьи моды лишние: не удаляем ничего.
    #[test]
    fn nothing_is_deleted_when_unsure() {
        let x = Sandbox::new();
        let a = x.build("A");
        x.put(&a, "a.jar");
        crate::mods::remove(&x.data, &a, "a.jar").unwrap();
        sweep(&x.data, 30).unwrap();
        x.age(90);
        std::fs::create_dir_all(x.data.archive()).unwrap();
        let bad = x.data.archive().join("bad.zip");
        std::fs::write(&bad, "не архив").unwrap();
        assert!(sweep(&x.data, 30).is_err());
        assert!(remove_unused(&x.data, None).is_err());
        assert!(list(&x.data).unwrap().problem.is_some(), "но список виден");
        assert!(x.exists("a.jar"));
        std::fs::remove_file(bad).unwrap();
        assert_eq!(sweep(&x.data, 30).unwrap().count, 1);
    }
}
