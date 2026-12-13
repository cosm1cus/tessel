# Скрипти: tessel-msg, події, хуки, підмапи

Tessel можна керувати ззовні так само, як клавішами: з консолі, з PowerShell-скриптів,
з планувальника завдань чи з інших програм. Для цього є:

- **`tessel-msg`** — консольна програма поруч із `tessel.exe`: надсилає команди, показує стан,
  друкує події;
- **хуки `[hooks]`** — ядро саме запускає твої команди на події (перемкнувся воркспейс, змінився
  фокус, відкрилось вікно, почалась гра…);
- **підмапи `[keys.submap.*]`** — режими клавіш, як `submap` у Hyprland (наприклад, «режим зміни
  розміру», де `h j k l` без Alt змінюють розмір вікна).

Довідник ключів конфігу — у [cli.md](cli.md).

---

## 1. tessel-msg

`tessel-msg.exe` лежить у тій самій теці, що й `tessel.exe`. У хуках вона доступна без шляху
(ядро додає свою теку на початок `PATH`). Щоб викликати її з будь-якої консолі — додай теку Tessel
до `PATH` користувача або пиши повний шлях.

```
tessel-msg [--compact] <команда> [аргументи…]
```

### 1.1. Команди ядра

Будь-яка команда, яку можна повісити на клавішу в `[keys]`, працює і тут — аргументи просто
склеюються через пробіл:

```powershell
tessel-msg workspace 3
tessel-msg move-to-workspace 5
tessel-msg focus left
tessel-msg exec wt.exe -p Yazi
tessel-msg reload
```

На успіх друкує `ok` і виходить з кодом `0`. Якщо команда невідома або не вдалась (немає такого
вікна, монітора, підмапи) — друкує `помилка: …` у stderr і виходить з кодом `1`.

Відповідь приходить **після** того, як ядро виконало команду і розіслало новий стан, тож
наступний `tessel-msg state` уже бачить результат.

Якщо назва команди ядра збігається з назвою запиту (`state`, `windows`…), відокрем її `--`:
`tessel-msg -- state` надішле ядру команду «state» (якої, щоправда, немає).

### 1.2. Команди, корисні для скриптів

| Команда | Що робить |
|---|---|
| `focus-window <hwnd>` | Фокус на вікно за HWND: десяткове (`132456`) або `0x…` (`0x2054a`). Якщо вікно на схованому воркспейсі — перемикає туди; мінімізоване — розгортає. |
| `focus-window <exe>` | Фокус на вікно програми: `firefox`, `Firefox.exe` (регістр і `.exe` неважливі). Повторний виклик — наступне вікно цієї ж програми (по колу). Шукає і в scratchpad. |
| `move-to-monitor <n>` | Перенести кероване вікно у фокусі на монітор `n` (1 — головний, далі зліва направо, як у `tessel-msg monitors`). Вікно стає на воркспейс, який зараз показує той монітор. |
| `move-to-monitor left\|right\|up\|down` | Те саме, на сусідній монітор у напрямку. |
| `exec-shell <рядок>` | Виконати рядок через `cmd /d /s /c` **без вікна консолі** і від імені звичайного користувача (не адміністратора). Можна `&&`, `>`, `%VAR%`. Ядро не чекає завершення. |
| `notify <текст>` | Показати плашку з текстом угорі по центру активного монітора на ~2,5 с (кольори з теми: `bg`, `ink`, `accent`). Довгий текст обрізається до 200 символів. |
| `submap <назва>` | Увійти в підмапу клавіш (див. розділ 4). |
| `submap reset` | Вийти з підмапи. |

Усі вони працюють і в `[keys]`:

```toml
[keys]
"alt+b" = "focus-window firefox"
"alt+shift+m" = "move-to-monitor right"
"alt+shift+n" = "exec-shell code %APPDATA%\\tessel\\config.toml"
```

### 1.3. Запити стану

Друкують JSON з відступами; `--compact` — одним рядком. Не-ASCII символи (кирилиця в заголовках)
екрануються як `ф`, тому вивід коректно читається з будь-якою кодовою сторінкою консолі,
а `ConvertFrom-Json` у PowerShell повертає нормальний текст.

| Запит | Що друкує |
|---|---|
| `tessel-msg state` | Повний стан ядра (формат — розділ 2.3). |
| `tessel-msg workspaces` | Масив з 9 воркспейсів: `n`, `monitor` (номер або `null`, якщо схований), `visible`, `focused` (показаний на активному моніторі), `windows` (кількість), `focus` (HWND), `fullscreen`. |
| `tessel-msg monitors` | Масив моніторів: `n`, `device`, `rect` (`x y w h`), `ws`, `focused`. |
| `tessel-msg windows` | Керовані вікна: `hwnd`, `exe`, `title`, `ws`, `floating`, `minimized`, `focused`, `scratch`; вікна scratchpad мають `"ws": null, "scratch": true`. |
| `tessel-msg focused` | Вікно у фокусі (той самий формат, що в `windows`) або `null`. |

Приклад:

```powershell
PS> tessel-msg focused
{
  "exe": "WindowsTerminal.exe",
  "floating": false,
  "focused": true,
  "hwnd": 1312930,
  "minimized": false,
  "scratch": false,
  "title": "PowerShell",
  "ws": 1
}

PS> (tessel-msg workspaces | ConvertFrom-Json) | Where-Object windows -gt 0 | Select-Object n, monitor, windows
```

### 1.4. Підписка на події

```
tessel-msg subscribe [подія…]
```

Друкує події рядками JSON (по одному об'єкту на рядок), поки її не зупиниш (Ctrl+C) або поки ядро
не завершиться. Без аргументів — усі події з розділу 2.1, крім `state` і `launcher`.
Можна перелічити потрібні: `tessel-msg subscribe workspace focus`; `all` — геть усе, разом зі
станом після кожної зміни.

```powershell
# показувати заголовок вікна у фокусі
tessel-msg subscribe focus | ForEach-Object {
    $e = $_ | ConvertFrom-Json
    "{0,-24} {1}" -f $e.exe, $e.title
}
```

Важливо: підписники отримують **кожну** зміну фокусу одразу, без «заспокоєння» (на відміну від
хука `on_focus`, див. розділ 3).

### 1.5. Коди виходу

| Код | Значення |
|---|---|
| 0 | успіх |
| 1 | ядро повернуло помилку (невідома команда, немає вікна…) |
| 2 | неправильні аргументи tessel-msg |
| 3 | ядро не запущене (канал не відкрився за 1 с) або не відповіло за 5 с |

---

## 2. Формати JSON

### 2.1. Події (`tessel-msg subscribe`)

Кожна подія — об'єкт з полем `"t"` (тип):

| Подія | JSON | Коли |
|---|---|---|
| `startup` | `{"t":"startup"}` | ядро запустилось (на практиці підписник її не встигає побачити — канал відкривається трохи пізніше) |
| `workspace` | `{"t":"workspace","ws":3,"monitor":1}` | на моніторі `monitor` (1…) показано воркспейс `ws` (1…9) |
| `focus` | `{"t":"focus","hwnd":1312930,"exe":"firefox.exe","title":"…"}` | фокус перейшов на кероване вікно |
| `open` | `{"t":"open","hwnd":…,"exe":"…","title":"…"}` | ядро почало керувати новим вікном |
| `close` | `{"t":"close","hwnd":…}` | вікно закрилось або більше не кероване |
| `monitors` | `{"t":"monitors"}` | підключили/відключили монітор, змінили роздільність чи масштаб |
| `game` | `{"t":"game","on":true}` | повноекранна гра на передньому плані (клавіші Tessel вимкнені) / гра закрилась |
| `pause` | `{"t":"pause","on":true}` | пауза Alt+Shift+P увімкнулась / вимкнулась |
| `submap` | `{"t":"submap","name":"resize"}`, `{"t":"submap","name":null}` | увійшли в підмапу / вийшли |
| `quit` | `{"t":"quit"}` | ядро завершується |
| `launcher` | `{"t":"launcher"}` | Alt+Space (лише за явним запитом) |
| `state` | `{"t":"state", …стан…}` | стан змінився (лише за явним запитом) |

### 2.2. Відповідь на команду

`{"t":"reply","id":42,"ok":true}` або `{"t":"reply","id":42,"ok":false,"error":"немає вікон foo.exe"}`.

### 2.3. Стан (`tessel-msg state`)

```json
{
  "monitors": [
    { "device": "\\\\.\\DISPLAY1", "rect": { "x": 0, "y": 0, "w": 2560, "h": 1440 }, "ws": 1, "focused": true }
  ],
  "workspaces": [
    { "n": 1, "windows": [ { "hwnd": 1312930, "exe": "firefox.exe", "floating": false, "minimized": false } ],
      "focus": 1312930, "fullscreen": false }
  ],
  "focused": 1312930,
  "paused": false,
  "game": false,
  "scratch": [],
  "scratch_shown": false,
  "submap": null
}
```

`workspaces` завжди містить 9 елементів. `submap` — назва активної підмапи або `null`.

### 2.4. Власний клієнт (без tessel-msg)

Канал: `\\.\pipe\tessel-ipc`, рядки JSON (UTF-8, кожен закінчується `\n`). Після під'єднання ядро
одразу надсилає останній стан (`{"t":"state",…}`), далі — новий стан після кожної зміни.

| Запит | Що робить |
|---|---|
| `{"t":"call","id":1,"cmd":"workspace 2"}` | виконати команду, отримати `{"t":"reply","id":1,…}` |
| `{"t":"command","cmd":"workspace 2"}` | виконати без відповіді (так робить бар) |
| `{"t":"subscribe","events":["focus","workspace"]}` | отримувати події хуків (порожній список — усі) |
| `{"t":"focus","hwnd":1312930}` | показати вікно (як клік у доці) |

**Не надсилай `{"t":"hello"}`** — це привітання оболонки (бару); ядро запам'ятовує з нього процес,
якому дозволено брати фокус.

---

## 3. Хуки `[hooks]`

Ядро запускає твої команди на події. Кожен ключ — рядок або список рядків:

```toml
[hooks]
exec_once = ["wt.exe", "powershell -NoProfile -File hooks\\startup.ps1"]
on_workspace = "powershell -NoProfile -ExecutionPolicy Bypass -File hooks\\workspace.ps1"
on_focus = []
on_game = '''powershell -NoProfile -Command "if ($env:TESSEL_STATE -eq 'on') { Stop-Process -Name OneDrive -ErrorAction SilentlyContinue }"'''
```

### 3.1. Як запускається команда

- через `cmd.exe /d /s /c "<команда>"` — тож працюють `&&`, `|`, `>`, `%TESSEL_WS%`.
  **Але** не підставляй `%TESSEL_TITLE%` / `%TESSEL_EXE%` прямо в рядок: заголовок задає будь-яка
  програма чи вебсторінка, і `&`, `|`, `>` у ньому стануть командами cmd. Читай їх у скрипті
  (`$env:TESSEL_TITLE` у PowerShell) — так безпечно;
- **без вікна консолі** (powershell, python тощо теж не блимають вікном); програми з вікнами
  (`wt.exe`, `notepad`) показуються як звичайно;
- **з правами звичайного користувача**, навіть коли ядро працює як адміністратор (токен Провідника),
  як і `exec`;
- робоча тека — тека конфігу `%APPDATA%\tessel`, тож скрипти поруч із `config.toml` можна писати
  без повного шляху (`hooks\workspace.ps1`);
- у `PATH` спереду — тека Tessel: `tessel-msg` доступна без шляху;
- ядро нічого не чекає: хуки працюють в окремих потоках і не гальмують вікна;
- команда довша за 1024 символи не запуститься (обмеження Windows для запуску з іншим токеном) —
  винось логіку у `.ps1`.

### 3.2. Події і змінні середовища

| Ключ | Подія | Змінні |
|---|---|---|
| `exec_once` | старт ядра (лише раз; при перечитуванні конфігу — ні) | `TESSEL_EVENT=startup` |
| `on_workspace` | показано воркспейс | `TESSEL_WS` (1…9), `TESSEL_MONITOR` (1…) — де саме |
| `on_focus` | фокус на кероване вікно | `TESSEL_HWND` (десяткове), `TESSEL_EXE`, `TESSEL_TITLE` |
| `on_open` | нове кероване вікно | `TESSEL_HWND`, `TESSEL_EXE`, `TESSEL_TITLE` |
| `on_close` | вікно закрилось | `TESSEL_HWND` |
| `on_monitors` | змінились монітори | — |
| `on_game` | ігровий режим | `TESSEL_STATE` = `on` / `off` |
| `on_pause` | пауза | `TESSEL_STATE` = `on` / `off` |
| `on_submap` | підмапа | `TESSEL_STATE` = `on` / `off`, `TESSEL_SUBMAP` (назва або порожньо) |

Завжди є `TESSEL_EVENT` (назва події: `startup`, `workspace`, `focus`, `open`, `close`, `monitors`,
`game`, `pause`, `submap`). `TESSEL_WS` і `TESSEL_MONITOR` є й в інших подіях: якщо подія сама їх
не містить — це воркспейс і монітор, активні на момент запуску (коли стан ядра вже відомий). Повний стан скрипт може взяти з
`tessel-msg state`.

### 3.3. Захист від зливи процесів

- `on_focus` спрацьовує не на кожне перемикання: фокус має «заспокоїтись» на `focus_debounce_ms`
  (150 мс). Швидка серія Alt+Tab чи `focus left/right` дасть **один** запуск — для останнього вікна;
- інші події запускаються через ~30 мс (щоб стан ядра встиг оновитись) і не зливаються;
- одночасно працює не більше 8 хуків; якщо всі 8 ще працюють — нова подія пропускається
  (запис у лозі);
- хук, що працює довше `timeout_s` (60 с), завершується разом із дочірніми процесами
  (`taskkill /T`). `exec_once` і `exec-shell` не обмежуються. `timeout_s = 0` — без обмеження.

### 3.4. Приклади (PowerShell)

Журнал перемикань воркспейсів — `%APPDATA%\tessel\hooks\workspace.ps1`:

```powershell
# TESSEL_WS, TESSEL_MONITOR — від ядра
"{0:HH:mm:ss} воркспейс {1} на моніторі {2}" -f (Get-Date), $env:TESSEL_WS, $env:TESSEL_MONITOR |
    Add-Content "$env:LOCALAPPDATA\tessel\workspaces.log"
```

```toml
[hooks]
on_workspace = "powershell -NoProfile -ExecutionPolicy Bypass -File hooks\\workspace.ps1"
```

Нове вікно Telegram — одразу на воркспейс 9 і повідомлення — `hooks\open.ps1`:

```powershell
if ($env:TESSEL_EXE -eq 'Telegram.exe') {
    tessel-msg focus-window $env:TESSEL_HWND | Out-Null
    tessel-msg move-to-workspace 9 | Out-Null
    tessel-msg notify "Telegram → 9" | Out-Null
}
```

(Для постійного розміщення простіше правило `[[rules]] match_exe = "Telegram" workspace = 9`;
хук — коли потрібна логіка.)

Ігровий режим: прибрати відволікання і повернути після гри — `hooks\game.ps1`:

```powershell
if ($env:TESSEL_STATE -eq 'on') {
    Stop-Process -Name 'Discord' -ErrorAction SilentlyContinue
} else {
    Start-Process "$env:LOCALAPPDATA\Discord\Update.exe" -ArgumentList '--processStart', 'Discord.exe'
}
```

Показати назву підмапи при вході — `hooks\submap.ps1`:

```powershell
if ($env:TESSEL_STATE -eq 'on') {
    tessel-msg notify "Режим: $env:TESSEL_SUBMAP (Esc — вихід)" | Out-Null
}
```

Автозапуск при старті Tessel:

```toml
[hooks]
exec_once = [
    "wt.exe",
    "powershell -NoProfile -WindowStyle Hidden -File hooks\\focus-feed.ps1",
]
```

Довгоживучий скрипт, що реагує на події (замість хука на кожну подію) — `hooks\focus-feed.ps1`:

```powershell
tessel-msg subscribe focus workspace | ForEach-Object {
    $e = $_ | ConvertFrom-Json
    switch ($e.t) {
        'focus'     { Set-Content "$env:TEMP\tessel-title.txt" $e.title }
        'workspace' { Set-Content "$env:TEMP\tessel-ws.txt" $e.ws }
    }
}
```

Рядок замість скрипту (у TOML — одинарні лапки `'…'`, щоб не екранувати `\` і `"`; якщо всередині
потрібна `'` — потрійні `'''…'''`):

```toml
on_pause = 'if "%TESSEL_STATE%"=="on" (tessel-msg notify Tessel на паузі)'
```

### 3.5. Діагностика

Лог ядра: `%LOCALAPPDATA%\tessel\tessel.log`. Помилки запуску хуків пишуться завжди
(`ERROR хук workspace: …`), кожен запуск — лише з `verbose_log = true` у `[general]`.

---

## 4. Підмапи клавіш (режими)

Підмапа — окремий набір клавіш, який діє, поки ти в ньому. Поки підмапа активна:

- спрацьовують **лише** її клавіші; глобальні Alt-комбінації не діють;
- усе, що не прив'язане в підмапі, іде програмі як зазвичай;
- **Esc** (без модифікаторів) виходить з підмапи, якщо Esc не перевизначено в ній самій;
- у грі й на паузі клавіші підмапи не перехоплюються;
- клавіші підмапи — **без обов'язкового Alt**: `"h"`, `"shift+h"`, `"ctrl+l"`, `"enter"`, `"esc"`;
- автоповтор (утримання клавіші) працює для `focus` і `resize`.

Назва активної підмапи — у стані (`"submap": "resize"`), вхід/вихід — подія `submap`
і запис у лозі.

### 4.1. Приклад: режим зміни розміру

```toml
[keys]
"alt+r" = "submap resize"

[keys.submap.resize]
"h" = "resize left"
"j" = "resize down"
"k" = "resize up"
"l" = "resize right"
"shift+h" = "move left"
"shift+j" = "move down"
"shift+k" = "move up"
"shift+l" = "move right"
"f" = "toggle-float"
"enter" = "submap reset"
# Esc виходить сам
```

Alt+R → тримаєш `l`, поки вікно не стане потрібної ширини → Enter або Esc.

### 4.2. Приклад: режим «запуск програм»

```toml
[keys]
"alt+o" = "submap launch"

[keys.submap.launch]
"t" = "exec wt.exe"
"b" = "focus-window firefox"
"c" = "exec code"
"e" = "exec explorer.exe"
```

Тут команди не виходять з підмапи самі — після запуску натисни Esc. Щоб виходити одразу, зроби
рядок для cmd: `"t" = "exec-shell start \"\" wt.exe & tessel-msg submap reset"`.

Підмапи можна вмикати й ззовні: `tessel-msg submap resize`, `tessel-msg submap reset`.
Якщо при перечитуванні конфігу активна підмапа зникла — Tessel виходить з неї.
