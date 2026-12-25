//! Раскладка папки данных. Общие файлы игры (версии, библиотеки, ассеты, Java)
//! лежат один раз на все сборки, у каждой сборки — только своя папка игры.
//!
//! ```text
//! <данные>/
//!   versions/<id>/<id>.json, <id>.jar, natives/
//!   libraries/...
//!   assets/indexes, objects, virtual, log_configs
//!   java/<компонент>/...   java/manifests/<компонент>.json
//!   instances/<сборка>/    — папка игры: миры, моды, настройки
//!   trash/, archive/       — корзина и архив сборок
//!   cache/                 — списки версий и кэш проверенных файлов
//! ```

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::de::DeserializeOwned;

use crate::error::{IoContext, Result, json};

#[derive(Debug, Clone)]
pub struct DataDir {
    root: PathBuf,
}

impl DataDir {
    /// Путь приводится к абсолютному: игра запускается из папки сборки,
    /// и относительные пути в её аргументах указывали бы не туда.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let root = std::path::absolute(&root).unwrap_or(root);
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn version_dir(&self, id: &str) -> PathBuf {
        self.root.join("versions").join(id)
    }

    pub fn version_json(&self, id: &str) -> PathBuf {
        self.version_dir(id).join(format!("{id}.json"))
    }

    pub fn client_jar(&self, id: &str) -> PathBuf {
        self.version_dir(id).join(format!("{id}.jar"))
    }

    pub fn natives_dir(&self, id: &str) -> PathBuf {
        self.version_dir(id).join("natives")
    }

    pub fn libraries(&self) -> PathBuf {
        self.root.join("libraries")
    }

    pub fn assets(&self) -> PathBuf {
        self.root.join("assets")
    }

    pub fn asset_index(&self, id: &str) -> PathBuf {
        self.assets().join("indexes").join(format!("{id}.json"))
    }

    pub fn asset_object(&self, hash: &str) -> PathBuf {
        self.assets().join("objects").join(&hash[..2]).join(hash)
    }

    pub fn virtual_assets(&self, index_id: &str) -> PathBuf {
        self.assets().join("virtual").join(index_id)
    }

    pub fn log_config(&self, id: &str) -> PathBuf {
        self.assets().join("log_configs").join(id)
    }

    pub fn java_dir(&self, component: &str) -> PathBuf {
        self.root.join("java").join(component)
    }

    pub fn java_manifest(&self, component: &str) -> PathBuf {
        self.root
            .join("java")
            .join("manifests")
            .join(format!("{component}.json"))
    }

    pub fn instances(&self) -> PathBuf {
        self.root.join("instances")
    }

    /// Корзина: удалённые сборки целиком, 30 дней (раздел 6.2 ТЗ).
    pub fn trash(&self) -> PathBuf {
        self.root.join("trash")
    }

    /// Архив: сборки, упакованные в zip, и их описания.
    pub fn archive(&self) -> PathBuf {
        self.root.join("archive")
    }

    pub fn instance(&self, name: &str) -> PathBuf {
        self.root.join("instances").join(name)
    }

    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }

    /// Кэш уже проверенных файлов (размер и дата → хеш).
    pub fn verified(&self) -> PathBuf {
        self.cache().join("verified.json")
    }
}

/// Одна запись за раз: временный файл у пути один, и две записи одного файла
/// сразу мешали бы друг другу.
static WRITE: Mutex<()> = Mutex::new(());

/// Тот же путь с припиской в конце: `config.json` → `config.json.bak`.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Записать файл целиком или никак: сначала во временный рядом, потом
/// переименовать. Оборванная запись (сбой, антивирус) не оставит полфайла.
/// Временный файл сбрасывается на диск до переименования: иначе после
/// отключения света на месте файла мог бы остаться пустой.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    replace(path, bytes, true)
}

/// То же для кэшей, без сброса на диск: пропадёт — посчитается заново. Записи
/// идут по одной: два потока не пишут в один временный файл.
pub(crate) fn write_quick(path: &Path, bytes: &[u8]) -> Result<()> {
    replace(path, bytes, false)
}

/// Годится ли версия игры или загрузчика из чужого файла. Из неё собираются
/// имя папки и адрес, поэтому «..», `/`, `:` и `#` недопустимы. Пробелы, `+` и
/// `∞` бывают и у настоящих версий.
pub(crate) fn version_ok(version: &str) -> bool {
    let bad = |c: char| c.is_control() || "/\\:*?\"<>|#%&".contains(c);
    !version.is_empty()
        && version.len() <= 100
        && !version.contains("..")
        && !version.starts_with(['.', ' '])
        && !version.ends_with(['.', ' '])
        && !version.contains(bad)
}

fn replace(path: &Path, bytes: &[u8], flush: bool) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).at(dir)?;
    }
    let _one = WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    let tmp = with_suffix(path, ".tmp");
    let mut file = std::fs::File::create(&tmp).at(&tmp)?;
    file.write_all(bytes).at(&tmp)?;
    if flush {
        file.sync_all().at(&tmp)?;
    }
    drop(file);
    std::fs::rename(&tmp, path).at(path)
}

/// Записать важный файл (настройки, аккаунты, описание сборки) и рядом —
/// запасную копию `*.bak`: по ней [`read_safe`] вернёт данные, если сам файл
/// испортится.
pub(crate) fn write_safe(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic(path, bytes)?;
    // Копия — подстраховка: сам файл уже на диске, и без неё всё работает.
    // Поэтому и сбрасывать её незачем: на жёстком диске это заметно долго.
    if let Err(e) = replace(&with_suffix(path, ".bak"), bytes, false) {
        tracing::warn!("запасная копия не записалась: {e}");
    }
    Ok(())
}

/// Отложить испорченный файл рядом, в `*.broken`: дальше на его месте появится
/// новый, а в старом могло остаться то, что ещё можно спасти.
pub(crate) fn keep_broken(path: &Path, bytes: &[u8]) {
    let aside = with_suffix(path, ".broken");
    // Уже отложен: список сборок перечитывается часто.
    if std::fs::read(&aside).is_ok_and(|b| b == bytes) {
        return;
    }
    if let Err(e) = write_atomic(&aside, bytes) {
        tracing::warn!("испорченный файл не удалось отложить: {e}");
    }
}

/// Запасная копия файла, если она есть и `check` её понимает.
pub(crate) fn read_backup<T>(
    path: &Path,
    check: impl Fn(&[u8]) -> Option<T>,
) -> Option<(Vec<u8>, T)> {
    let bytes = std::fs::read(with_suffix(path, ".bak")).ok()?;
    let value = check(&bytes)?;
    Some((bytes, value))
}

/// То же, но сам файл ещё и чинится: на его место ложится копия.
pub(crate) fn restore_backup<T>(path: &Path, check: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    let (bytes, value) = read_backup(path, check)?;
    tracing::warn!(
        "{} повреждён — данные взяты из запасной копии",
        path.display()
    );
    if let Err(e) = write_atomic(path, &bytes) {
        tracing::warn!("вернуть запасную копию на место не удалось: {e}");
    }
    Some(value)
}

/// Что нашлось на месте важного файла.
#[derive(Debug)]
pub(crate) enum Stored<T> {
    Missing,
    Fine(T),
    /// Сам файл испорчен, данные — из запасной копии.
    Backup(T),
}

/// Прочитать JSON, записанный [`write_safe`]. Испорченный файл откладывается в
/// `*.broken`; ошибка — только если не помогла и запасная копия.
pub(crate) fn read_stored<T: DeserializeOwned>(path: &Path, what: &str) -> Result<Stored<T>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Stored::Missing),
        Err(e) => return Err(e).at(path),
    };
    match json(&bytes, what) {
        Ok(value) => Ok(Stored::Fine(value)),
        Err(e) => {
            keep_broken(path, &bytes);
            restore_backup(path, |b| json(b, what).ok())
                .map(Stored::Backup)
                .ok_or(e)
        }
    }
}

/// То же, когда неважно, откуда данные; `None` — файла нет.
pub(crate) fn read_safe<T: DeserializeOwned>(path: &Path, what: &str) -> Result<Option<T>> {
    Ok(match read_stored(path, what)? {
        Stored::Missing => None,
        Stored::Fine(value) | Stored::Backup(value) => Some(value),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_cannot_leave_the_data_folder() {
        for good in [
            "1.21.1",
            "26.1.2.130",
            "0.16.10+build.3",
            "1.14.2 Pre-Release 1",
            "20w14∞",
            "3D Shareware v1.34",
            "1.7.10-10.13.4.1614-1.7.10",
        ] {
            assert!(version_ok(good), "{good}");
        }
        for bad in [
            "",
            "..",
            "../../evil",
            "0.16.10/profile/json#/../evil",
            "C:\\x",
            "1.21 ",
            ".hidden",
            "a\nb",
        ] {
            assert!(!version_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn broken_file_comes_back_from_the_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        assert!(read_safe::<Vec<u32>>(&path, "числа").unwrap().is_none());

        write_safe(&path, b"[1,2]").unwrap();
        // Свет выключили во время записи: файл пустой.
        std::fs::write(&path, b"").unwrap();
        assert!(matches!(
            read_stored::<Vec<u32>>(&path, "числа").unwrap(),
            Stored::Backup(v) if v == [1, 2]
        ));
        // Файл починен: дальше он читается сам.
        assert!(matches!(
            read_stored::<Vec<u32>>(&path, "числа").unwrap(),
            Stored::Fine(v) if v == [1, 2]
        ));

        // Копия тоже испорчена — ошибка, а испорченный файл отложен.
        std::fs::write(&path, b"[1,").unwrap();
        std::fs::write(with_suffix(&path, ".bak"), b"").unwrap();
        assert!(read_safe::<Vec<u32>>(&path, "числа").is_err());
        assert_eq!(
            std::fs::read(with_suffix(&path, ".broken")).unwrap(),
            b"[1,"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"[1,", "сам файл не тронут");
    }

    #[test]
    fn writes_of_one_file_do_not_collide() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        std::thread::scope(|s| {
            for n in 0..4u32 {
                let path = &path;
                s.spawn(move || {
                    for i in 0..10u32 {
                        write_atomic(path, format!("[{n},{i}]").as_bytes()).unwrap();
                    }
                });
            }
        });
        assert!(read_safe::<Vec<u32>>(&path, "числа").unwrap().is_some());
    }
}
