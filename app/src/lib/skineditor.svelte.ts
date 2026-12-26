// Открытый редактор скина (раздел 5.9 ТЗ). Живёт отдельно от экрана: ушли в
// другой раздел или игра закрыла окно — рисунок на месте (черновик).

import { fromBase64, modern, resizeArms, clean, toBase64 } from "./skinedit";

const DRAFT = "skin-draft";
/// Сколько шагов помнит «Отменить».
const HISTORY = 100;

export interface Session {
  name: string;
  slim: boolean;
  /// Скин библиотеки, который правят; `null` — новый.
  from: string | null;
  image: ImageData;
  /// Есть несохранённое.
  dirty: boolean;
}

export const editor = $state({
  open: false,
  /// Меняется с каждым мазком: холсты перерисуются.
  rev: 0,
  canUndo: false,
  canRedo: false,
  /// Есть брошенный рисунок, к которому можно вернуться.
  draft: localStorage.getItem(DRAFT) !== null,
});

let session = $state.raw<Session | null>(null);
type Step = { data: Uint8ClampedArray; slim: boolean };
let undo: Step[] = [];
let redo: Step[] = [];

export const current = () => session;

function touched() {
  editor.rev++;
  editor.canUndo = undo.length > 0;
  editor.canRedo = redo.length > 0;
}

function saveDraft() {
  if (!session) return;
  const { name, slim, from, image } = session;
  try {
    localStorage.setItem(DRAFT, JSON.stringify({ name, slim, from, data: toBase64(image.data) }));
    editor.draft = true;
  } catch {
    // Нет места — рисовать это не мешает, пропадёт только черновик.
  }
}

export function dropDraft() {
  localStorage.removeItem(DRAFT);
  editor.draft = false;
}

/// Начать рисовать: новый скин или правка существующего.
export function start(name: string, image: ImageData, slim: boolean, from: string | null) {
  session = { name, slim, from, image: clean(modern(image), slim), dirty: false };
  undo = [];
  redo = [];
  editor.open = true;
  touched();
}

/// Вернуться к брошенному рисунку.
export function resume(): boolean {
  try {
    const d = JSON.parse(localStorage.getItem(DRAFT) ?? "null");
    const image = d && fromBase64(String(d.data));
    if (!image) throw new Error("черновик не читается");
    start(String(d.name ?? "Мой скин"), image, !!d.slim, typeof d.from === "string" ? d.from : null);
    session = { ...session!, dirty: true };
    return true;
  } catch {
    dropDraft();
    return false;
  }
}

/// Запомнить состояние перед мазком.
export function remember() {
  if (!session) return;
  undo.push({ data: new Uint8ClampedArray(session.image.data), slim: session.slim });
  if (undo.length > HISTORY) undo.shift();
  redo = [];
}

/// Мазок ничего не изменил — шаг не нужен.
export function forgetStep() {
  undo.pop();
}

/// Пиксели изменились (рисунок правится на месте).
export const painted = () => editor.rev++;

/// Росчерк закончен.
export function commit() {
  if (!session) return;
  session = { ...session, dirty: true };
  touched();
  saveDraft();
}

function step(from: Step[], to: Step[]) {
  const s = from.pop();
  if (!s || !session) return;
  to.push({ data: new Uint8ClampedArray(session.image.data), slim: session.slim });
  session = { ...session, slim: s.slim, image: new ImageData(new Uint8ClampedArray(s.data), 64, 64), dirty: true };
  touched();
  saveDraft();
}
export const undoStep = () => step(undo, redo);
export const redoStep = () => step(redo, undo);

export function setArms(slim: boolean) {
  if (!session || session.slim === slim) return;
  remember();
  session = { ...session, slim, image: resizeArms(session.image, slim), dirty: true };
  touched();
  saveDraft();
}

export function rename(name: string) {
  if (session) session = { ...session, name };
}

/// Сохранено в библиотеку под этим id.
export function saved(id: string) {
  if (session) session = { ...session, from: id, dirty: false };
  dropDraft();
}

export function close() {
  session = null;
  undo = [];
  redo = [];
  editor.open = false;
}
