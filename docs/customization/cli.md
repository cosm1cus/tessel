# Довідник: хуки, підмапи, команди для скриптів

Ключі конфігу (`%APPDATA%\tessel\config.toml`) для скриптів і режимів клавіш. Пояснення, формати
подій і приклади PowerShell — у [scripting.md](scripting.md).

Усі секції необов'язкові: без них Tessel поводиться так само, як раніше. Помилка в цих секціях
(неправильний тип, невідома клавіша чи команда) не ламає конфіг — лише запис `WARN` у лозі ядра
(`%LOCALAPPDATA%\tessel\tessel.log`), решта працює.

## `[hooks]`

Кожен `exec_once` / `on_*` — рядок або список рядків. Команда виконується через
`cmd /d /s /c` без вікна консолі, з правами звичайного користувача, у теці `%APPDATA%\tessel`.

| Ключ | Тип | Типово | Опис |
|---|---|---|---|
| `exec_once` | рядок / список | `[]` | Один раз при старті ядра. Не обмежується таймаутом. |
| `on_workspace` | рядок / список | `[]` | Показано воркспейс. `TESSEL_WS`, `TESSEL_MONITOR`. |
| `on_focus` | рядок / список | `[]` | Фокус на кероване вікно (після `focus_debounce_ms`). `TESSEL_HWND`, `TESSEL_EXE`, `TESSEL_TITLE`. |
| `on_open` | рядок / список | `[]` | Нове кероване вікно. `TESSEL_HWND`, `TESSEL_EXE`, `TESSEL_TITLE`. |
| `on_close` | рядок / список | `[]` | Вікно закрилось / більше не кероване. `TESSEL_HWND`. |
| `on_monitors` | рядок / список | `[]` | Змінились монітори. |
| `on_game` | рядок / список | `[]` | Ігровий режим увімкнувся / вимкнувся. `TESSEL_STATE` = `on`/`off`. |
| `on_pause` | рядок / список | `[]` | Пауза увімкнулась / вимкнулась. `TESSEL_STATE` = `on`/`off`. |
| `on_submap` | рядок / список | `[]` | Вхід / вихід з підмапи. `TESSEL_STATE`, `TESSEL_SUBMAP`. |
| `focus_debounce_ms` | число | `150` | Скільки мс фокус має не змінюватись, щоб запустити `on_focus` (серія перемикань → один запуск). |
| `timeout_s` | число | `60` | Хук, що працює довше, завершується з дочірніми процесами. `0` — без обмеження. |

**Безпека:** заголовок вікна (`TESSEL_TITLE`) задає будь-яка програма чи вебсторінка. Не підставляй
`%TESSEL_TITLE%` / `%TESSEL_EXE%` прямо в рядок для cmd — символи `&`, `|`, `>` у заголовку стануть
командами. Читай їх у скрипті: `$env:TESSEL_TITLE` у PowerShell.

Змінна `TESSEL_EVENT` (назва події) є завжди; `TESSEL_WS` / `TESSEL_MONITOR` — у кожній події,
коли стан ядра вже відомий (для `on_workspace` — з самої події). Одночасно працює не більше 8 хуків
із таймаутом.

```toml
[hooks]
exec_once = ["wt.exe"]
on_workspace = "powershell -NoProfile -ExecutionPolicy Bypass -File hooks\\workspace.ps1"
on_focus = 'powershell -NoProfile -Command "Set-Content $env:TEMP\tessel-focus.txt $env:TESSEL_TITLE"'
on_game = ["powershell -NoProfile -File hooks\\game.ps1"]
focus_debounce_ms = 150
timeout_s = 60
```

## `[keys.submap.<назва>]`

Підмапа клавіш: `"клавіша" = "команда"`. Клавіші — як у `[keys]`, але **Alt не обов'язковий**
(`"h"`, `"shift+h"`, `"ctrl+l"`, `"enter"`, `"esc"`, `"f5"`…). Увійти — команда `submap <назва>`,
вийти — `submap reset` або Esc (якщо Esc не прив'язаний у самій підмапі).

Поки підмапа активна, діють лише її клавіші; решта клавіш іде програмам як зазвичай.
Порожня підмапа (`[keys.submap.idle]` без ключів) — «режим, у якому Tessel нічого не перехоплює,
крім Esc».

```toml
[keys]
"alt+r" = "submap resize"

[keys.submap.resize]
"h" = "resize left"
"j" = "resize down"
"k" = "resize up"
"l" = "resize right"
"enter" = "submap reset"
```

## Нові команди

Працюють у `[keys]`, у підмапах, у `tessel-msg <команда>` і в IPC.

| Команда | Аргумент | Опис |
|---|---|---|
| `submap <назва>` | назва з `[keys.submap]` | Увійти в підмапу. Невідома назва — помилка. |
| `submap reset` | — | Вийти з підмапи. |
| `focus-window <ціль>` | HWND (`132456`, `0x2054a`) або exe (`firefox`, `Code.exe`) | Фокус на вікно; для exe повторний виклик — наступне вікно програми. |
| `move-to-monitor <ціль>` | номер (1…) або `left`/`right`/`up`/`down` | Перенести вікно у фокусі на монітор (на його поточний воркспейс). |
| `exec-shell <рядок>` | рядок для `cmd /c` | Виконати без вікна консолі, як користувач (не адміністратор). |
| `notify <текст>` | текст | Плашка з текстом угорі активного монітора на ~2,5 с. |

## Стан і події

- `tessel-msg state` → поле `"submap"`: назва активної підмапи або `null`;
- події для підписників (`tessel-msg subscribe`): `startup`, `workspace`, `focus`, `open`, `close`,
  `monitors`, `game`, `pause`, `submap`, `quit` (+ `state`, `launcher` на вимогу).

Формати — у [scripting.md](scripting.md#2-формати-json).
