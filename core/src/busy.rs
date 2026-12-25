//! Кто сейчас меняет сборку. Установка модов, откат, архив и перенос папки
//! данных идут минутами, и начинаются они из разных мест: кнопки в окне,
//! фоновые обновления, запуск игры. Две такие операции над одной сборкой сразу
//! оставили бы её наполовину изменённой, поэтому каждая сначала занимает
//! сборку, а вторая получает понятный отказ.
//!
//! Операция занята, пока жив её [`Hold`]: освобождать ничего не нужно, даже
//! если работа закончилась ошибкой.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::error::{Error, Result};
use crate::paths::DataDir;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Scope {
    /// Меняется одна сборка.
    Build(String),
    /// Общая работа, которая сборкам не мешает: ставится новая сборка,
    /// проверяются обновления.
    Shared,
    /// Нельзя ничего, кроме неё: переносится вся папка данных.
    Alone,
}

struct Op {
    id: u64,
    root: PathBuf,
    scope: Scope,
    /// Что делается, словами: «ставятся моды».
    what: String,
}

struct Ops {
    next: u64,
    list: Vec<Op>,
}

static OPS: Mutex<Ops> = Mutex::new(Ops {
    next: 0,
    list: Vec::new(),
});

fn ops() -> MutexGuard<'static, Ops> {
    OPS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Операция идёт, пока жив этот объект.
#[derive(Debug)]
#[must_use = "операция считается законченной, как только объект уничтожен"]
pub struct Hold(u64);

impl Drop for Hold {
    fn drop(&mut self) {
        ops().list.retain(|op| op.id != self.0);
    }
}

impl Ops {
    /// Что мешает начать операцию `scope`.
    fn conflict(&self, data: &DataDir, scope: &Scope) -> Option<&Op> {
        self.list
            .iter()
            .filter(|op| op.root == data.root())
            .find(|op| match (scope, &op.scope) {
                (_, Scope::Alone) | (Scope::Alone, _) => true,
                (Scope::Build(a), Scope::Build(b)) => a == b,
                _ => false,
            })
    }

    fn start(&mut self, data: &DataDir, scope: Scope, what: &str) -> Hold {
        self.next += 1;
        self.list.push(Op {
            id: self.next,
            root: data.root().to_path_buf(),
            scope,
            what: what.to_string(),
        });
        Hold(self.next)
    }
}

/// Занять сборку. `what` — что с ней делается: «обновляются моды».
pub fn build(data: &DataDir, id: &str, what: &str) -> Result<Hold> {
    let mut ops = ops();
    let scope = Scope::Build(id.to_string());
    if let Some(op) = ops.conflict(data, &scope) {
        return Err(Error::Other(match op.scope {
            Scope::Alone => format!("{} — подождите, пока закончится", op.what),
            _ => format!("сборка занята: {}. Подождите, пока закончится", op.what),
        }));
    }
    Ok(ops.start(data, scope, what))
}

/// Общая работа с папкой данных: одновременно с ней можно всё, кроме переноса.
pub fn shared(data: &DataDir, what: &str) -> Result<Hold> {
    let mut ops = ops();
    if let Some(op) = ops.conflict(data, &Scope::Shared) {
        return Err(Error::Other(format!(
            "{} — подождите, пока закончится",
            op.what
        )));
    }
    Ok(ops.start(data, Scope::Shared, what))
}

/// Работа, при которой ничего другого идти не должно.
pub fn alone(data: &DataDir, what: &str) -> Result<Hold> {
    let mut ops = ops();
    if let Some(op) = ops.conflict(data, &Scope::Alone) {
        return Err(Error::Other(format!(
            "сейчас {} — подождите, пока закончится",
            op.what
        )));
    }
    Ok(ops.start(data, Scope::Alone, what))
}

/// Что сейчас делается со сборкой; `None` — она свободна.
pub fn with_build(data: &DataDir, id: &str) -> Option<String> {
    ops()
        .conflict(data, &Scope::Build(id.to_string()))
        .map(|op| op.what.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_operation_per_build() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::new(dir.path());
        let first = build(&data, "a", "ставятся моды").unwrap();
        assert_eq!(with_build(&data, "a").as_deref(), Some("ставятся моды"));
        let e = build(&data, "a", "архив").unwrap_err().to_string();
        assert!(e.contains("ставятся моды"), "{e}");

        // Другая сборка и та же сборка в другой папке данных — свободны.
        let _b = build(&data, "b", "архив").unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let _other = build(&DataDir::new(elsewhere.path()), "a", "архив").unwrap();

        drop(first);
        assert_eq!(with_build(&data, "a"), None);
        let _again = build(&data, "a", "архив").unwrap();
    }

    #[test]
    fn moving_the_data_waits_for_everything() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::new(dir.path());
        let mods = build(&data, "a", "ставятся моды").unwrap();
        let check = shared(&data, "проверяются обновления").unwrap();
        // Общая работа сборкам не мешает.
        let _b = build(&data, "b", "архив");
        drop(_b);
        assert!(alone(&data, "перенос").is_err());
        drop(mods);
        let e = alone(&data, "перенос").unwrap_err().to_string();
        assert!(e.contains("проверяются обновления"), "{e}");
        drop(check);

        let moving = alone(&data, "идёт перенос").unwrap();
        assert!(build(&data, "a", "архив").is_err());
        assert!(shared(&data, "установка").is_err());
        assert!(alone(&data, "перенос").is_err());
        assert_eq!(with_build(&data, "a").as_deref(), Some("идёт перенос"));
        drop(moving);
        assert!(build(&data, "a", "архив").is_ok());
    }

    /// Работа оборвалась ошибкой или паникой — сборка всё равно свободна.
    #[test]
    fn failure_frees_the_build() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::new(dir.path());
        let failed = std::panic::catch_unwind(|| {
            let _hold = build(&data, "a", "ставятся моды").unwrap();
            panic!("проверка");
        });
        assert!(failed.is_err());
        assert_eq!(with_build(&data, "a"), None);
    }
}
