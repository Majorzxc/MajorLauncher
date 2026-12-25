//! Вкладки страницы сборки (миры, моды, скриншоты, логи) и статистика.
//! Окно называет сборку и имя файла — пути строит ядро.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use majorlauncher_core::Builds;
use majorlauncher_core::content::{self, FileEntry, Folder, LogFile, LogText, World};
use majorlauncher_core::error::Error;
use majorlauncher_core::library::{Library, TakenOut};
use majorlauncher_core::playtime::{Filter, Stats, Summary, resolve_worlds, summarize};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::builds::blocking;
use crate::{AppState, CmdResult, text};

fn game_dir(state: &State<AppState>, id: &str) -> CmdResult<std::path::PathBuf> {
    Builds::new(state.data()?).game_dir(id).map_err(text)
}

/// Версия сборки до 1.6: вместо ресурспаков у неё текстурпаки (`Folder::TexturePacks`).
fn legacy(state: &State<AppState>, id: &str) -> CmdResult<bool> {
    let data = state.data()?;
    let build = Builds::new(data.clone()).get(id).map_err(text)?;
    Ok(majorlauncher_core::launch::legacy_layout(
        &data,
        &build.version,
    ))
}

/// Папка сборки и папка паков под её версию.
fn place(
    state: &State<AppState>,
    id: &str,
    folder: Folder,
) -> CmdResult<(std::path::PathBuf, Folder)> {
    let legacy = folder == Folder::ResourcePacks && legacy(state, id)?;
    Ok((game_dir(state, id)?, folder.for_version(legacy)))
}

#[tauri::command]
pub async fn build_files(
    state: State<'_, AppState>,
    id: String,
    folder: Folder,
) -> CmdResult<Vec<FileEntry>> {
    let (dir, folder) = place(&state, &id, folder)?;
    blocking(move || content::files(&dir, folder).map_err(text)).await
}

/// Добавить в сборку файлы, выбранные игроком. Возвращает ошибки по файлам.
#[tauri::command]
pub async fn build_add_files(
    state: State<'_, AppState>,
    id: String,
    folder: Folder,
    paths: Vec<String>,
) -> CmdResult<Vec<String>> {
    let data = state.data()?;
    let _hold = match folder {
        Folder::Mods => Some(
            state
                .hold_soon(&data, &id, "добавляются моды", "добавляйте моды")
                .await?,
        ),
        _ => None,
    };
    let (dir, folder) = place(&state, &id, folder)?;
    let paths: Vec<std::path::PathBuf> = paths.into_iter().map(Into::into).collect();
    blocking(move || {
        if folder == Folder::Mods {
            crate::snapshots::before(&data, &id, "перед добавлением своих файлов")?;
        }
        Ok(content::add_files(&dir, folder, &paths))
    })
    .await
}

#[tauri::command]
pub fn build_set_enabled(
    state: State<AppState>,
    id: String,
    folder: Folder,
    file: String,
    enabled: bool,
) -> CmdResult<String> {
    let _hold = match folder {
        Folder::Mods => Some(state.hold(
            &state.data()?,
            &id,
            "меняются моды",
            "включайте и выключайте моды",
        )?),
        _ => None,
    };
    let (dir, folder) = place(&state, &id, folder)?;
    content::set_enabled(&dir, folder, &file, enabled).map_err(text)
}

/// Убрать ресурспак или шейдер из этой сборки: в других он остаётся.
#[tauri::command]
pub async fn build_remove_pack(
    state: State<'_, AppState>,
    id: String,
    folder: Folder,
    file: String,
) -> CmdResult<TakenOut> {
    if folder == Folder::Mods || folder == Folder::Screenshots {
        return Err("так убираются только ресурспаки и шейдеры".into());
    }
    let data = state.data()?;
    let (dir, folder) = place(&state, &id, folder)?;
    blocking(move || {
        Library::new(&data)
            .take_out(folder, &file, &id, &dir)
            .map_err(|e| match e {
                // Открытый в игре архив Windows удалить не даёт.
                Error::Io { ref source, .. } if source.raw_os_error() == Some(32) => {
                    "файл занят: закройте игру и попробуйте снова".into()
                }
                e => text(e),
            })
    })
    .await
}

#[tauri::command]
pub async fn build_worlds(state: State<'_, AppState>, id: String) -> CmdResult<Vec<World>> {
    let dir = game_dir(&state, &id)?;
    blocking(move || content::worlds(&dir).map_err(text)).await
}

#[tauri::command]
pub async fn build_logs(state: State<'_, AppState>, id: String) -> CmdResult<Vec<LogFile>> {
    let dir = game_dir(&state, &id)?;
    blocking(move || content::logs(&dir).map_err(text)).await
}

/// Миниатюра скриншота как data URL.
#[tauri::command]
pub async fn build_thumbnail(
    state: State<'_, AppState>,
    id: String,
    file: String,
) -> CmdResult<String> {
    let data = state.data()?;
    let dir = game_dir(&state, &id)?;
    blocking(move || {
        let png = content::thumbnail(&data, &dir, &file).map_err(text)?;
        Ok(format!("data:image/png;base64,{}", STANDARD.encode(png)))
    })
    .await
}

/// Скриншот для окна обрезки обложки (уменьшенный).
#[tauri::command]
pub async fn build_screenshot(
    state: State<'_, AppState>,
    id: String,
    file: String,
) -> CmdResult<String> {
    let dir = game_dir(&state, &id)?;
    blocking(move || {
        let picture = content::screenshot_preview(&dir, &file).map_err(text)?;
        Ok(crate::builds::data_url(&picture))
    })
    .await
}

/// Скриншот целиком — для просмотра в окне.
#[tauri::command]
pub async fn build_screenshot_full(
    state: State<'_, AppState>,
    id: String,
    file: String,
) -> CmdResult<String> {
    let dir = game_dir(&state, &id)?;
    blocking(move || {
        let picture = content::screenshot_full(&dir, &file).map_err(text)?;
        Ok(crate::builds::data_url(&picture))
    })
    .await
}

/// Убрать скриншот в корзину Windows.
#[tauri::command]
pub async fn build_trash_screenshot(
    state: State<'_, AppState>,
    id: String,
    file: String,
) -> CmdResult<()> {
    let dir = game_dir(&state, &id)?;
    blocking(move || content::trash_screenshot(&dir, &file).map_err(text)).await
}

/// Текст лога или краш-отчёта для просмотра в окне.
#[tauri::command]
pub async fn build_log_text(
    state: State<'_, AppState>,
    id: String,
    file: String,
) -> CmdResult<LogText> {
    let dir = game_dir(&state, &id)?;
    blocking(move || content::read_log(&dir, &file).map_err(text)).await
}

/// Показать файл в проводнике (выделенным).
#[tauri::command]
pub fn build_reveal(
    app: AppHandle,
    state: State<AppState>,
    id: String,
    target: Target,
) -> CmdResult<()> {
    let path = target_path(&state, &id, target)?;
    app.opener().reveal_item_in_dir(path).map_err(text)
}

/// Что открыть в проводнике или в программе по умолчанию.
#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    /// Папка внутри сборки: mods, saves, screenshots…
    Folder {
        name: String,
    },
    /// Файл из папки сборки (скриншот).
    File {
        folder: Folder,
        file: String,
    },
    World {
        folder: String,
    },
    Log {
        file: String,
    },
}

#[tauri::command]
pub fn build_open(
    app: AppHandle,
    state: State<AppState>,
    id: String,
    target: Target,
) -> CmdResult<()> {
    let path = target_path(&state, &id, target)?;
    app.opener()
        .open_path(path.display().to_string(), None::<&str>)
        .map_err(text)
}

fn target_path(state: &State<AppState>, id: &str, target: Target) -> CmdResult<std::path::PathBuf> {
    let dir = &game_dir(state, id)?;
    Ok(match target {
        Target::Folder { name } => {
            let allowed = [
                "mods",
                "resourcepacks",
                "shaderpacks",
                "screenshots",
                "saves",
                "logs",
                "crash-reports",
                "backups",
            ];
            if !allowed.contains(&name.as_str()) {
                return Err(format!("папку «{name}» открыть нельзя"));
            }
            let path = match name.as_str() {
                "resourcepacks" if legacy(state, id)? => dir.join("texturepacks"),
                _ => dir.join(&name),
            };
            std::fs::create_dir_all(&path).map_err(text)?;
            path
        }
        Target::File { folder, file } => {
            // Только скриншоты: «открыть» мод .jar запустило бы его как программу.
            if folder != Folder::Screenshots {
                return Err("открыть можно только скриншот".into());
            }
            let (dir, folder) = place(state, id, folder)?;
            content::inside(&dir, folder, &file).map_err(text)?
        }
        Target::World { folder } => {
            if folder.contains(['/', '\\', ':']) || folder == ".." || folder == "." {
                return Err(format!("недопустимое имя мира «{folder}»"));
            }
            dir.join("saves").join(folder)
        }
        Target::Log { file } => content::log_path(dir, &file).map_err(text)?,
    })
}

#[tauri::command]
pub async fn stats_summary(state: State<'_, AppState>, filter: Filter) -> CmdResult<Summary> {
    let data = state.data()?;
    blocking(move || {
        let mut records = Stats::new(&data).load().map_err(text)?;
        // Миры сборок читаются один раз на сборку: названия из level.dat.
        let mut cache: HashMap<String, Vec<(String, String)>> = HashMap::new();
        let mut worlds = |build: &str| {
            cache
                .entry(build.to_string())
                .or_insert_with(|| {
                    let dir = Builds::new(data.clone())
                        .game_dir(build)
                        .unwrap_or_else(|_| data.instance(build));
                    content::world_names(&dir)
                })
                .clone()
        };
        resolve_worlds(&mut records, &mut worlds);
        let mut summary = summarize(&records, &filter);
        summary.rename_worlds(&mut worlds);
        Ok(summary)
    })
    .await
}
