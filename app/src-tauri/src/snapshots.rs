//! Снапшоты сборки: список, «Сделать снапшот», откат, удаление. Снапшот перед
//! изменением сборки делают сами команды изменений через [`before`].

use majorlauncher_core::snapshots::{self, Info};
use majorlauncher_core::{DataDir, busy};
use tauri::State;

use crate::builds::blocking;
use crate::{AppState, CmdResult, text};

/// Сохранить состояние сборки перед изменением. Не вышло — изменение не
/// «Создавать снапшоты сами» (`StorageSettings::auto_snapshots`).
pub static AUTO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Применить настройки хранения: число снапшотов и сами ли они делаются.
pub fn apply(st: &majorlauncher_core::StorageSettings) {
    AUTO.store(st.auto_snapshots, std::sync::atomic::Ordering::Relaxed);
    snapshots::set_keep(st.keep_snapshots as usize);
}

/// делаем: без снапшота его нельзя будет откатить.
pub fn before(data: &DataDir, id: &str, reason: &str) -> CmdResult<()> {
    if !AUTO.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    snapshots::take(data, id, reason, false)
        .map(|_| ())
        .map_err(|e| format!("не удалось сохранить снапшот сборки перед изменением: {e}"))
}

/// То же в фоне — для команд, которые сами идут асинхронно.
pub async fn before_async(data: &DataDir, id: &str, reason: String) -> CmdResult<()> {
    let (data, id) = (data.clone(), id.to_string());
    blocking(move || before(&data, &id, &reason)).await
}

#[tauri::command]
pub async fn snapshots_list(state: State<'_, AppState>, id: String) -> CmdResult<Vec<Info>> {
    let data = state.data()?;
    blocking(move || snapshots::list(&data, &id).map_err(text)).await
}

/// «Сделать снапшот» по кнопке: такой не удаляется сам.
#[tauri::command]
pub async fn snapshot_take(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    let data = state.data()?;
    // Во время игры можно, а пока сборку меняют — вышла бы смесь.
    let _hold = busy::build(&data, &id, "делается снапшот").map_err(text)?;
    blocking(move || {
        snapshots::take(&data, &id, "сделан вручную", true)
            .map(|_| ())
            .map_err(text)
    })
    .await
}

/// Откатить сборку к снапшоту. Пока сборка запускается или идёт, нельзя:
/// игра держит файлы модов.
#[tauri::command]
pub async fn snapshot_restore(
    state: State<'_, AppState>,
    id: String,
    snapshot: String,
) -> CmdResult<()> {
    let data = state.data()?;
    let _hold = state.hold(&data, &id, "идёт откат", "откатите её")?;
    blocking(move || snapshots::restore(&data, &id, &snapshot).map_err(text)).await
}

#[tauri::command]
pub async fn snapshot_delete(
    state: State<'_, AppState>,
    id: String,
    snapshot: String,
) -> CmdResult<()> {
    let data = state.data()?;
    let _hold = busy::build(&data, &id, "удаляется снапшот").map_err(text)?;
    blocking(move || snapshots::delete(&data, &id, &snapshot).map_err(text)).await
}
