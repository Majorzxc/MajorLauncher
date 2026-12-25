//! Библиотека (разделы 5.4 и 5.18 ТЗ). Файл хранится один раз в `library/`,
//! в сборки попадает жёсткой ссылкой — на диске он один, сколько бы сборок
//! его ни использовали. Ресурспаки и шейдеры раскладываются перед запуском
//! по списку «где использовать»; моды из каталога кладутся в сборку сразу,
//! и дальше главная — папка модов сборки (выключенный или удалённый там мод
//! лаунчер обратно не вернёт).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::builds::now;
use crate::content::Folder;
use crate::error::{Error, IoContext, Result};
use crate::paths::DataDir;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub folder: Folder,
    pub file: String,
    pub size: u64,
    pub added: u64,
    /// Класть во все сборки.
    #[serde(default)]
    pub all_builds: bool,
    /// Или только в эти.
    #[serde(default)]
    pub builds: Vec<String>,
    /// Откуда файл: проект и версия на Modrinth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// С какого времени мод не нужен ни одной сборке (секунды с 1970 года).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_since: Option<u64>,
}

/// Файл из каталога Modrinth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub project_id: String,
    pub version_id: String,
    pub title: String,
    pub version_number: String,
    pub sha1: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct LibraryFile {
    #[serde(default)]
    items: Vec<Item>,
}

pub struct Library {
    root: PathBuf,
}

/// `library.json` правят окно, фоновые обновления и установка из каталога —
/// без замка две правки сразу затирали бы друг друга (прочитали обе, записала
/// последняя). Держится на всё «прочитать — поменять — записать».
static EDIT: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn edit_lock() -> std::sync::MutexGuard<'static, ()> {
    EDIT.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn check_folder(folder: Folder) -> Result<()> {
    match folder {
        Folder::ResourcePacks | Folder::ShaderPacks => Ok(()),
        _ => Err(Error::Other(
            "в библиотеке пока только ресурспаки и шейдеры".into(),
        )),
    }
}

impl Library {
    pub fn new(data: &DataDir) -> Self {
        Self {
            root: data.root().join("library"),
        }
    }

    fn path(&self, folder: Folder, file: &str) -> PathBuf {
        self.root.join(folder.dir()).join(file)
    }

    fn load(&self) -> Result<LibraryFile> {
        let meta = self.root.join("library.json");
        Ok(crate::paths::read_safe(&meta, "библиотека")?.unwrap_or_default())
    }

    fn save(&self, file: &LibraryFile) -> Result<()> {
        let meta = self.root.join("library.json");
        let text = serde_json::to_vec_pretty(file).expect("библиотека сериализуется");
        // С запасной копией: без library.json не видно, какие паки в каких сборках.
        crate::paths::write_safe(&meta, &text)
    }

    pub fn list(&self) -> Result<Vec<Item>> {
        Ok(self.load()?.items)
    }

    /// Добавить файл (zip), выбранный игроком. Он копируется в библиотеку.
    pub fn add(&self, folder: Folder, src: &Path) -> Result<Item> {
        check_folder(folder)?;
        let file = src
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| n.to_lowercase().ends_with(".zip"))
            .ok_or_else(|| Error::Other("нужен файл .zip".into()))?
            .to_string();
        let _lock = edit_lock();
        let mut lib = self.load()?;
        if lib
            .items
            .iter()
            .any(|i| i.folder == folder && i.file == file)
        {
            return Err(Error::Other(format!("«{file}» уже есть в библиотеке")));
        }
        let to = self.path(folder, &file);
        std::fs::create_dir_all(to.parent().expect("есть папка")).at(&to)?;
        std::fs::copy(src, &to).at(src)?;
        let item = Item {
            folder,
            size: std::fs::metadata(&to).at(&to)?.len(),
            file,
            added: now(),
            all_builds: true,
            builds: Vec::new(),
            source: None,
            idle_since: None,
        };
        lib.items.push(item.clone());
        self.save(&lib)?;
        Ok(item)
    }

    /// Где использовать: во всех сборках или в выбранных.
    pub fn set(
        &self,
        folder: Folder,
        file: &str,
        all_builds: bool,
        builds: Vec<String>,
    ) -> Result<Item> {
        let _lock = edit_lock();
        let mut lib = self.load()?;
        let item = lib
            .items
            .iter_mut()
            .find(|i| i.folder == folder && i.file == file)
            .ok_or_else(|| Error::Other(format!("«{file}» нет в библиотеке")))?;
        item.all_builds = all_builds;
        item.builds = builds;
        let out = item.clone();
        self.save(&lib)?;
        Ok(out)
    }

    /// Убрать из библиотеки и из сборок, куда его положила библиотека.
    pub fn remove(&self, folder: Folder, file: &str, game_dirs: &[PathBuf]) -> Result<()> {
        let _lock = edit_lock();
        let mut lib = self.load()?;
        let path = self.path(folder, file);
        if let Ok(meta) = std::fs::metadata(&path) {
            for dir in game_dirs {
                let copy = dir.join(folder.dir()).join(file);
                if is_same(&meta, &copy) {
                    let _ = std::fs::remove_file(&copy);
                }
            }
            std::fs::remove_file(&path).at(&path)?;
        }
        lib.items
            .retain(|i| !(i.folder == folder && i.file == file));
        self.save(&lib)
    }

    /// Куда класть файл из каталога. Имя занято другим файлом — к имени
    /// добавляется версия. Под этим именем записана эта же версия, но файл
    /// повреждён («Скачать заново») — он заменяется.
    pub(crate) fn store_name(
        &self,
        folder: Folder,
        file: &str,
        sha1: &str,
        version_id: &str,
    ) -> String {
        let path = self.path(folder, file);
        let same_version = || {
            self.load().is_ok_and(|lib| {
                lib.items.iter().any(|i| {
                    i.folder == folder
                        && i.file == file
                        && i.source
                            .as_ref()
                            .is_some_and(|s| s.version_id == version_id)
                })
            })
        };
        let taken = path.exists()
            && !same_version()
            && !crate::verify::sha1_file(&path).is_ok_and(|h| h.eq_ignore_ascii_case(sha1));
        if !taken {
            return file.to_string();
        }
        match file.rsplit_once('.') {
            Some((stem, ext)) => format!("{stem}-{version_id}.{ext}"),
            None => format!("{file}-{version_id}"),
        }
    }

    pub(crate) fn store_path(&self, folder: Folder, file: &str) -> PathBuf {
        self.path(folder, file)
    }

    /// Записать скачанные из каталога файлы (они уже лежат в библиотеке). Все
    /// сразу, одной записью: в сборке из каталога модов сотни.
    pub(crate) fn register(&self, folder: Folder, files: Vec<(String, Source)>) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let _lock = edit_lock();
        let mut lib = self.load()?;
        for (file, source) in files {
            let path = self.path(folder, &file);
            let size = std::fs::metadata(&path).at(&path)?.len();
            match lib
                .items
                .iter_mut()
                .find(|i| i.folder == folder && i.file == file)
            {
                Some(item) => {
                    item.size = size;
                    item.source = Some(source);
                    item.idle_since = None;
                }
                None => lib.items.push(Item {
                    folder,
                    file,
                    size,
                    added: now(),
                    all_builds: false,
                    builds: Vec::new(),
                    source: Some(source),
                    idle_since: None,
                }),
            }
        }
        self.save(&lib)
    }

    /// Забрать файл из сборки в библиотеку (перенос): мод убран из сборки, но
    /// не потерян. Имя занято другим файлом — к имени добавляется время.
    pub(crate) fn adopt(&self, folder: Folder, path: &Path) -> Result<Item> {
        let name = path
            .file_name()
            .map(|n| {
                n.to_string_lossy()
                    .trim_end_matches(".disabled")
                    .to_string()
            })
            .ok_or_else(|| Error::Other("непонятное имя файла".into()))?;
        let mut file = name.clone();
        if self.path(folder, &file).exists() {
            file = match name.rsplit_once('.') {
                Some((stem, ext)) => format!("{stem}-{}.{ext}", now()),
                None => format!("{name}-{}", now()),
            };
        }
        let to = self.path(folder, &file);
        std::fs::create_dir_all(to.parent().expect("есть папка")).at(&to)?;
        if std::fs::rename(path, &to).is_err() {
            std::fs::copy(path, &to).at(&to)?;
            std::fs::remove_file(path).at(path)?;
        }
        let _lock = edit_lock();
        let mut lib = self.load()?;
        let item = Item {
            folder,
            size: std::fs::metadata(&to).at(&to)?.len(),
            file,
            added: now(),
            all_builds: false,
            builds: Vec::new(),
            source: None,
            idle_since: None,
        };
        lib.items.push(item.clone());
        self.save(&lib)?;
        Ok(item)
    }

    /// Файлы модов, которых нет в списке библиотеки: установка оборвалась
    /// между скачиванием и записью.
    pub(crate) fn lost_mods(&self) -> Result<Vec<PathBuf>> {
        let dir = self.root.join(Folder::Mods.dir());
        let known: std::collections::HashSet<String> = self
            .load()?
            .items
            .into_iter()
            .filter(|i| i.folder == Folder::Mods)
            .map(|i| i.file.to_lowercase())
            .collect();
        let read = match std::fs::read_dir(&dir) {
            Ok(read) => read,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).at(&dir),
        };
        Ok(read
            .flatten()
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_lowercase();
                name.ends_with(".jar") && !known.contains(&name)
            })
            .map(|e| e.path())
            .collect())
    }

    /// Отметить моды, которые не нужны ни одной сборке, и убрать те из
    /// каталога, что не нужны дольше `days` дней (0 — не убирать). Свои файлы
    /// остаются всегда: скачать их снова неоткуда. `lost` — потерянные файлы,
    /// их пора записать. Возвращает убранное.
    pub(crate) fn tidy_mods(
        &self,
        needed: impl Fn(&str) -> bool,
        lost: Vec<Item>,
        days: u32,
    ) -> Result<Vec<Item>> {
        let _lock = edit_lock();
        let mut lib = self.load()?;
        let before = lib.items.clone();
        for item in lost {
            if !lib
                .items
                .iter()
                .any(|i| i.folder == item.folder && i.file == item.file)
            {
                lib.items.push(item);
            }
        }
        let now = now();
        let term = u64::from(days) * 24 * 60 * 60;
        let mut gone = Vec::new();
        lib.items.retain_mut(|i| {
            if i.folder != Folder::Mods {
                return true;
            }
            if needed(&i.file) {
                i.idle_since = None;
                return true;
            }
            // Часы перевели назад — срок считается заново.
            let since = i.idle_since.filter(|t| *t <= now).unwrap_or(now);
            i.idle_since = Some(since);
            if days == 0 || i.source.is_none() || now - since < term {
                return true;
            }
            let path = self.path(i.folder, &i.file);
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    tracing::warn!("{} не удалился из библиотеки: {e}", path.display());
                    true
                }
                _ => {
                    gone.push(i.clone());
                    false
                }
            }
        });
        if lib.items != before {
            self.save(&lib)?;
        }
        Ok(gone)
    }

    /// Файлы, распакованные из архива, — снова жёсткими ссылками на
    /// библиотеку. Иначе мод занимал бы место дважды, а в библиотеке
    /// числился бы ненужным.
    pub(crate) fn relink(&self, game_dir: &Path) -> Result<usize> {
        let mut linked = 0;
        for item in self.load()?.items {
            let from = self.path(item.folder, &item.file);
            let Ok(meta) = std::fs::metadata(&from) else {
                continue;
            };
            for name in [item.file.clone(), format!("{}.disabled", item.file)] {
                let to = game_dir.join(item.folder.dir()).join(name);
                let same_size = std::fs::metadata(&to).is_ok_and(|m| m.len() == meta.len());
                if !same_size || is_same(&meta, &to) {
                    continue;
                }
                // Имя и размер — ещё не тот же файл.
                let (a, b) = (
                    crate::verify::sha1_file(&from)?,
                    crate::verify::sha1_file(&to)?,
                );
                if a == b {
                    crate::install::link_file(&from, &to)?;
                    linked += 1;
                }
            }
        }
        Ok(linked)
    }

    /// Убрать файл из библиотеки совсем (вредоносный код).
    pub(crate) fn forget(&self, folder: Folder, file: &str) -> Result<()> {
        let _lock = edit_lock();
        let mut lib = self.load()?;
        lib.items
            .retain(|i| !(i.folder == folder && i.file == file));
        self.save(&lib)?;
        let path = self.path(folder, file);
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).at(&path),
            _ => Ok(()),
        }
    }

    /// Ресурспак или шейдер из каталога — ещё и в эту сборку.
    pub(crate) fn use_in(&self, folder: Folder, file: &str, build: &str) -> Result<()> {
        let _lock = edit_lock();
        let mut lib = self.load()?;
        if let Some(item) = lib
            .items
            .iter_mut()
            .find(|i| i.folder == folder && i.file == file)
            && !item.all_builds
            && !item.builds.iter().any(|b| b == build)
        {
            item.builds.push(build.to_string());
            self.save(&lib)?;
        }
        Ok(())
    }

    /// Положить файл библиотеки в папку сборки сейчас.
    pub(crate) fn link(&self, folder: Folder, file: &str, game_dir: &Path) -> Result<PathBuf> {
        let from = self.path(folder, file);
        let to = game_dir.join(folder.dir()).join(file);
        crate::install::link_file(&from, &to)?;
        Ok(to)
    }

    /// Разложить ресурспаки и шейдеры по сборкам сейчас (после «Где
    /// использовать» и добавления): куда выбран — положить, откуда выбор снят —
    /// убрать (только файл библиотеки, свой файл с тем же именем не трогаем).
    pub fn sync(&self, data: &DataDir) -> Result<()> {
        let builds: Vec<_> = crate::builds::Builds::new(data.clone())
            .list()?
            .into_iter()
            .filter(|b| b.state == crate::builds::State::Active)
            .map(|b| {
                (
                    b.instance.id.clone(),
                    crate::launch::home_dir(data, &b.instance),
                )
            })
            .collect();
        for item in self.load()?.items {
            if item.folder == Folder::Mods {
                continue;
            }
            let Ok(meta) = std::fs::metadata(self.path(item.folder, &item.file)) else {
                continue;
            };
            for (id, dir) in &builds {
                let wanted = item.all_builds || item.builds.iter().any(|b| b == id);
                let here = dir.join(item.folder.dir()).join(&item.file);
                if !wanted && is_same(&meta, &here) {
                    let _ = std::fs::remove_file(&here);
                }
            }
        }
        for (id, dir) in &builds {
            self.link_into(id, dir)?;
        }
        Ok(())
    }

    /// Перед запуском: положить в сборку ресурспаки и шейдеры, что ей положены.
    /// Моды так не раскладываются — их кладёт установка из каталога.
    pub fn link_into(&self, build: &str, game_dir: &Path) -> Result<()> {
        for item in self.load()?.items {
            if item.folder == Folder::Mods {
                continue;
            }
            if !item.all_builds && !item.builds.iter().any(|b| b == build) {
                continue;
            }
            let from = self.path(item.folder, &item.file);
            let to = game_dir.join(item.folder.dir()).join(&item.file);
            if to.exists() || !from.exists() {
                continue;
            }
            std::fs::create_dir_all(to.parent().expect("есть папка")).at(&to)?;
            // Жёсткая ссылка — тот же файл без копии. На другом диске так нельзя,
            // тогда обычная копия.
            if std::fs::hard_link(&from, &to).is_err() {
                std::fs::copy(&from, &to).at(&to)?;
            }
        }
        Ok(())
    }
}

/// Тот же файл, что в библиотеке: у жёсткой ссылки те же размер и время.
pub(crate) fn is_same(lib: &std::fs::Metadata, other: &Path) -> bool {
    std::fs::metadata(other)
        .is_ok_and(|m| m.len() == lib.len() && m.modified().ok() == lib.modified().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_go_into_builds_once() {
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path().join("data"));
        let lib = Library::new(&data);
        let src = root.path().join("Faithful.zip");
        std::fs::write(&src, "pack").unwrap();
        assert!(lib.add(Folder::Mods, &src).is_err());
        lib.add(Folder::ResourcePacks, &src).unwrap();
        assert!(
            lib.add(Folder::ResourcePacks, &src).is_err(),
            "второй раз не добавляется"
        );

        let a = root.path().join("a");
        let b = root.path().join("b");
        lib.link_into("a", &a).unwrap();
        assert!(a.join("resourcepacks/Faithful.zip").exists());

        // Только для сборки «b».
        lib.set(
            Folder::ResourcePacks,
            "Faithful.zip",
            false,
            vec!["b".into()],
        )
        .unwrap();
        lib.link_into("b", &b).unwrap();
        assert!(b.join("resourcepacks/Faithful.zip").exists());

        // Свой файл с тем же именем в сборке не трогаем.
        let c = root.path().join("c");
        std::fs::create_dir_all(c.join("resourcepacks")).unwrap();
        std::fs::write(c.join("resourcepacks/Faithful.zip"), "свой пак, другой").unwrap();

        lib.remove(
            Folder::ResourcePacks,
            "Faithful.zip",
            &[a.clone(), b.clone(), c.clone()],
        )
        .unwrap();
        assert!(!a.join("resourcepacks/Faithful.zip").exists());
        assert!(!b.join("resourcepacks/Faithful.zip").exists());
        assert!(c.join("resourcepacks/Faithful.zip").exists());
        assert!(lib.list().unwrap().is_empty());
    }

    /// Выбор «Где использовать» действует сразу, не дожидаясь запуска.
    #[test]
    fn sync_follows_choice_without_launch() {
        use crate::builds::{Builds, LoaderChoice};
        use crate::loaders::Loader;
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path().join("data"));
        let lib = Library::new(&data);
        let src = root.path().join("Pack.zip");
        std::fs::write(&src, "pack").unwrap();
        lib.add(Folder::ResourcePacks, &src).unwrap();
        let builds = Builds::new(data.clone());
        let vanilla = || LoaderChoice {
            loader: Loader::Vanilla,
            version: None,
        };
        // Новая сборка сразу получает пак «во всех сборках».
        let a = builds.create("A", "1.21.1", vanilla(), None).unwrap();
        let b = builds.create("B", "1.21.1", vanilla(), None).unwrap();
        let in_a = data.instance(&a.id).join("resourcepacks/Pack.zip");
        let in_b = data.instance(&b.id).join("resourcepacks/Pack.zip");
        assert!(in_a.exists() && in_b.exists());

        lib.set(Folder::ResourcePacks, "Pack.zip", false, vec![b.id.clone()])
            .unwrap();
        lib.sync(&data).unwrap();
        assert!(!in_a.exists(), "выбор снят — убран");
        assert!(in_b.exists());

        // Свой файл с тем же именем не трогаем.
        std::fs::write(&in_a, "свой, другой").unwrap();
        lib.sync(&data).unwrap();
        assert!(in_a.exists());
    }

    #[test]
    fn damaged_catalog_file_is_replaced_not_duplicated() {
        let root = tempfile::tempdir().unwrap();
        let data = DataDir::new(root.path().join("data"));
        let lib = Library::new(&data);
        let path = lib.store_path(Folder::Mods, "sodium.jar");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "испорчен").unwrap();
        let source = |version: &str| Source {
            project_id: "AANobbMI".into(),
            version_id: version.into(),
            title: "Sodium".into(),
            version_number: "0.6".into(),
            sha1: "aaaa".into(),
        };
        lib.register(Folder::Mods, vec![("sodium.jar".into(), source("v1"))])
            .unwrap();
        // Та же версия — заменить испорченный файл.
        assert_eq!(
            lib.store_name(Folder::Mods, "sodium.jar", "aaaa", "v1"),
            "sodium.jar"
        );
        // Другая версия с тем же именем файла — рядом.
        assert_eq!(
            lib.store_name(Folder::Mods, "sodium.jar", "bbbb", "v2"),
            "sodium-v2.jar"
        );
    }
}
