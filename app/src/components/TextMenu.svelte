<script lang="ts">
  // Меню правой кнопки в полях ввода — своё вместо меню WebView2: в том есть
  // «Импорт паролей», «Другие инструменты» и прочее не про лаунчер.
  // Переключатели, галочки и ползунки — тоже <input>, но меню им не нужно.
  import { toast } from "../lib/toast.svelte";
  import ContextMenu, { type MenuItem } from "./ContextMenu.svelte";

  type Field = HTMLInputElement | HTMLTextAreaElement;

  const TEXT = ["text", "search", "url", "email", "tel", "password", "number"];
  let menu = $state<{ x: number; y: number; items: MenuItem[] } | null>(null);

  function selected(f: Field): string {
    // У числовых полей выделение узнать нельзя — считаем, что выбрано всё.
    if (f.type === "number") return f.value;
    return f.value.slice(f.selectionStart ?? 0, f.selectionEnd ?? 0);
  }

  // Через execCommand: поле само сообщает об изменении, и Ctrl+Z работает.
  function replace(f: Field, text: string) {
    f.focus();
    if (f.type === "number") f.select();
    document.execCommand(text ? "insertText" : "delete", false, text);
  }

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      toast("Не удалось скопировать — попробуйте Ctrl+C", { error: true });
      return false;
    }
  }

  async function paste(f: Field) {
    try {
      const text = await navigator.clipboard.readText();
      // Поле однострочное — переводы строк в нём ни к чему.
      if (text) replace(f, f instanceof HTMLTextAreaElement ? text : text.replace(/\s*[\r\n]+\s*/g, " ").trim());
    } catch {
      toast("Не удалось вставить — попробуйте Ctrl+V", { error: true });
    }
  }

  function open(e: MouseEvent) {
    menu = null;
    const f = (e.target instanceof Element ? e.target.closest("input, textarea") : null) as Field | null;
    if (!f || f.disabled || (f instanceof HTMLInputElement && !TEXT.includes(f.type))) return;
    const text = selected(f);
    const secret = f.type === "password";
    const can = (ok: boolean, run: () => void) => (ok ? run : undefined);
    menu = {
      x: e.clientX,
      y: e.clientY,
      items: [
        {
          label: "Вырезать",
          icon: "minus",
          onclick: can(!!text && !secret && !f.readOnly, async () => {
            if (await copy(text)) replace(f, "");
          }),
        },
        { label: "Копировать", icon: "copy", onclick: can(!!text && !secret, () => copy(text)) },
        { label: "Вставить", icon: "import", onclick: can(!f.readOnly, () => paste(f)) },
        {
          label: "Выбрать всё",
          icon: "check",
          divider: true,
          onclick: can(!!f.value, () => {
            f.focus();
            f.select();
          }),
        },
      ],
    };
  }
</script>

<svelte:window
  oncontextmenu={open}
  onkeydowncapture={(e) => {
    // Esc закрывает меню, а не окно под ним.
    if (menu && e.key === "Escape") {
      e.stopPropagation();
      menu = null;
    }
  }}
/>

{#if menu}
  {#key menu}<ContextMenu x={menu.x} y={menu.y} items={menu.items} onclose={() => (menu = null)} />{/key}
{/if}
