//! «Оптимизировать» и система: железо ПК, системные предупреждения у сборки,
//! сама оптимизация по настройкам игрока (раздел 5.7 ТЗ).

use majorlauncher_core::health::{self, Hardware};
use majorlauncher_core::mods::Issue;
use majorlauncher_core::optimize::{self, Advice, OptimizeSettings, Report, Step};
use majorlauncher_core::{Builds, Config, DataDir, GameSettings};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::builds::blocking;
use crate::{AppState, CmdResult, text};

/// Железо ПК — для раздела «Оптимизация» в настройках.
#[tauri::command]
pub async fn hardware_info() -> CmdResult<Hardware> {
    blocking(|| Ok(health::hardware())).await
}

#[tauri::command]
pub fn set_optimize(state: State<AppState>, optimize: OptimizeSettings) -> CmdResult<Config> {
    let mut config = state.config.lock().unwrap();
    config.set_optimize(optimize).map_err(text)?;
    Ok(config.get().clone())
}

/// Есть ли интернет: отвечает ли Modrinth (через прокси из настроек). Без него
/// можно играть в скачанные сборки, а каталог, обновления и вход Ely.by
/// недоступны.
#[tauri::command]
pub async fn net_online(state: State<'_, AppState>) -> CmdResult<bool> {
    Ok(state.http.online().await)
}

/// Настройки питания Windows (из предупреждения про «Экономию энергии»).
#[tauri::command]
pub fn open_power_settings(app: AppHandle) -> CmdResult<()> {
    app.opener()
        .open_url("ms-settings:powersleep", None::<&str>)
        .map_err(text)
}

/// Системные предупреждения сборки: место, память, видеокарта, питание.
pub fn system_issues(data: &DataDir, id: &str, game: &GameSettings, mods: usize) -> Vec<Issue> {
    let Ok(instance) = Builds::new(data.clone()).get(id) else {
        return Vec::new();
    };
    health::issues(data, &instance, game, mods, &health::hardware())
}

/// Что изменит «Оптимизировать» — рассказ до нажатия, ничего не меняет.
#[tauri::command]
pub async fn optimize_preview(state: State<'_, AppState>, id: String) -> CmdResult<Vec<Step>> {
    let data = state.data()?;
    let (opts, game) = {
        let config = state.config.lock().unwrap();
        (config.get().optimize.clone(), config.get().game.clone())
    };
    optimize::preview(&state.http, &data, &id, &opts, &game)
        .await
        .map_err(text)
}

/// «FPS не вырос?»: что могло помешать.
#[tauri::command]
pub async fn optimize_advice(state: State<'_, AppState>, id: String) -> CmdResult<Vec<Advice>> {
    let data = state.data()?;
    let game = state.config.lock().unwrap().get().game.clone();
    blocking(move || optimize::advice(&data, &id, &game).map_err(text)).await
}

/// Оптимизировать сборку: только пункты `chosen`. Прогресс — в «Загрузках»,
/// итог — отчёт по шагам.
#[tauri::command]
pub async fn optimize_build(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    chosen: Option<Vec<String>>,
) -> CmdResult<Report> {
    let data = state.data()?;
    let _hold = state.hold(&data, &id, "идёт оптимизация", "оптимизируйте её")?;
    let (opts, game) = {
        let config = state.config.lock().unwrap();
        (config.get().optimize.clone(), config.get().game.clone())
    };
    let name = Builds::new(data.clone()).get(&id).map_err(text)?.name;
    let task = crate::tasks::start(&app, "Оптимизация", format!("сборка «{name}»"));
    let progress = task.progress();
    let stage = {
        let task = task.clone();
        move |s: &str| task.stage(s)
    };
    let result = optimize::run(
        &state.http,
        &data,
        &id,
        &opts,
        &game,
        chosen.as_deref(),
        &progress,
        &stage,
    )
    .await;
    task.finish(&result);
    result.map_err(text)
}
