# Лаунчер: налаштування

Лаунчер (Alt+Space) — аналог rofi / wofi. Усе налаштовується в `%APPDATA%\tessel\config.toml`:

- **поведінка** — секція `[launcher]` і її підсекції (вкладки, записи, префікси, клавіші, джерела);
- **вигляд** — `[style.launcher]` (накладається на секцію `[launcher]` поточної теми).

Конфіг перечитується сам: поведінка — під час наступного відкриття лаунчера, вигляд — одразу
(оболонка перевіряє файл кожні 2 с). Помилки не ламають лаунчер: невідомі вкладки, дії чи зламані
записи пропускаються з попередженням у `%LOCALAPPDATA%\tessel\tessel-shell.log`. Якщо ж у файлі
помилка TOML або значення не того типу (`max_results = "багато"`), увесь конфіг замінюється
типовим, а причина пишеться в лог.

Без жодних нових ключів лаунчер виглядає і працює так само, як раніше.

## Зміст

1. [Клавіші](#клавіші)
2. [`[launcher]` — загальне](#launcher--загальне)
3. [Джерела вкладки «Програми»](#джерела-вкладки-програми)
4. [Префікси](#префікси)
5. [Власні записи](#власні-записи)
6. [Дії на Enter](#дії-на-enter)
7. [Власні вкладки](#власні-вкладки): теки, записи, скрипти
8. [Пошук папок: виключення і диски](#пошук-папок-виключення-і-диски)
9. [Вигляд: `[style.launcher]`](#вигляд-stylelauncher)
10. [tessel-dmenu](#tessel-dmenu)
11. [Приклади](#приклади)

## Клавіші

| Клавіша | Дія |
|---|---|
| ↑ ↓, Tab / Shift+Tab, Ctrl+J / Ctrl+K, Ctrl+N / Ctrl+P | вибір |
| PageUp / PageDown | на сторінку |
| Enter, Ctrl+Enter, Shift+Enter, Ctrl+Shift+Enter | дія над елементом (див. [Дії на Enter](#дії-на-enter)) |
| Ctrl+Tab / Ctrl+Shift+Tab | наступна / попередня вкладка |
| Ctrl+1 … Ctrl+9 | вкладка за номером |
| Ctrl+U | очистити рядок |
| Ctrl+Backspace | стерти слово |
| Ctrl+V | вставити (перший рядок буфера) |
| Backspace у порожньому рядку | у вкладці-скрипті — на рівень вище |
| Esc, клік поза вікном | закрити |

## `[launcher]` — загальне

```toml
[launcher]
default_tab = "apps"
tabs = []
max_results = 60
web_search = "https://www.google.com/search?q={q}"
web_name = "Google"
```

| Ключ | Типово | Опис |
|---|---|---|
| `default_tab` | `"apps"` | Вкладка, з якої відкривається лаунчер: `"apps"`, `"folders"`, `"start"` або `name` власної вкладки. Невідома — перша вкладка. |
| `tabs` | `[]` | Порядок і набір вкладок. Порожньо — `apps`, `folders`, `start`, потім усі власні в порядку опису. Якщо задано — лише перелічені (так можна сховати вбудовану, наприклад `tabs = ["apps", "projects"]`). |
| `max_results` | `60` | Скільки рядків результату тримати (видно — `rows` зі стилю, решта гортається). |
| `web_search` | Google | Шаблон пошуку; `{q}` — запит (кодується для URL). Без `{q}` запит дописується в кінець. |
| `web_name` | `"Google"` | Підпис під рядками пошуку в інтернеті. |

Вбудовані вкладки:

| id | Назва | Що показує |
|---|---|---|
| `apps` | Програми | програми з меню «Пуск», власні записи, відкриті вікна, калькулятор, префікси |
| `folders` | Папки | папки всіх NTFS-дисків (індекс у ядрі; потрібні права адміністратора) |
| `start` | Start | закріплені в меню «Пуск» сіткою і всі програми за абеткою |

Назву, гліф, символ рядка вводу, підказки вбудованої вкладки можна змінити так само, як для
власної — `[[launcher.tab]]` з `name = "apps"` (джерело вбудованої вкладки змінити не можна):

```toml
[[launcher.tab]]
name = "apps"
title = "Apps"
icon = "\uE8FD"
placeholder = "що запустити?"
footer = "↵ запустити   Ctrl+Shift+↵ адмін   Esc"
```

## Джерела вкладки «Програми»

```toml
[launcher.sources]
apps = true      # програми з меню «Пуск» (shell:AppsFolder)
windows = true   # відкриті вікна (з'являються, коли є запит)
calc = true      # калькулятор без префікса: «2+2» одразу дає «= 4»
web = true       # останній рядок «Шукати в інтернеті: …»
entries = true   # власні записи [[launcher.entry]] без tab або з tab = "apps"
```

Калькулятор з префіксом (`= 2*7`) працює навіть з `calc = false`.

## Префікси

### Вбудовані

```toml
[launcher.builtin_prefixes]
run = ">"       # «> notepad C:\a.txt» — виконати команду (Ctrl+Shift+Enter — від адміністратора)
web = "?"       # «? rust traits» — пошук в інтернеті (web_search)
folders = "/"   # «/» — одразу до вкладки «Папки», решта рядка — запит
calc = "="      # «= 2^10» — калькулятор
```

Порожній рядок вимикає префікс (`folders = ""` — «/» стане звичайним символом).

### Власні: `[[launcher.prefix]]`

| Ключ | Опис |
|---|---|
| `key` | Префікс. Із символів (`"!"`, `"!g"`, `"#"`) спрацьовує одразу; з літер (`"yt"`) — лише після пробілу, щоб «ytmusic» шукався як звичайно. Регістр не важливий. |
| `url` | URL з `{q}` — запит кодується для URL (`котики` → `%D0%BA…`). |
| `exec` | Команда з `{q}` — запит підставляється як є. |
| `tab` | Перейти на вкладку, решта рядка — запит у ній. |
| `title` | Назва в рядку результату (`YouTube: котики`); типово — `key`. |
| `icon` | Гліф або шлях до іконки. |

Потрібне рівно одне з `url` / `exec` / `tab`. Префікси діють у вкладці «Програми» (і у «Start», бо
друк там перемикає на «Програми»). Довші ключі перевіряються першими; власні — раніше за вбудовані.

```toml
[[launcher.prefix]]
key = "yt"
title = "YouTube"
url = "https://www.youtube.com/results?search_query={q}"

[[launcher.prefix]]
key = "gh"
title = "GitHub"
url = "https://github.com/search?q={q}"

[[launcher.prefix]]
key = "!"
title = "PowerShell"
exec = "wt.exe pwsh -NoExit -Command {q}"

[[launcher.prefix]]
key = "p"
tab = "projects"     # «p tes» → вкладка «Проєкти» з пошуком «tes»
```

## Власні записи

`[[launcher.entry]]` — що завгодно, що можна запустити: команда, файл, папка, ярлик, URL.

| Ключ | Типово | Опис |
|---|---|---|
| `name` | — (обов'язково) | Назва; по ній нечіткий пошук. |
| `exec` | — (обов'язково) | Команда (`"code D:\\x"`), шлях (`"%USERPROFILE%\\Notes"`, `"~\\a.txt"`), `shell:…` або URL. `%VAR%` і `~` розкриваються. |
| `args` | `""` | Аргументи окремо — зручно, коли шлях у `exec` має пробіли. |
| `icon` | `""` | Шлях до exe / ico / png / jpg (або `.lnk`) чи гліф (`"\uE774"`). Порожньо — іконка файлу з `exec`, для URL — глобус, для команд — термінал. |
| `keywords` | `[]` | Додаткові слова для пошуку. |
| `admin` | `false` | Завжди запускати від адміністратора. |
| `tab` | `""` | Вкладка, де показувати; порожньо — «Програми». |
| `sub` | `""` | Підпис під назвою; порожньо — `exec`. |

Записи ранжуються як програми: нечіткий пошук + історія запусків (часто й нещодавно
запущені — вище; без запиту список сортується за історією).

```toml
[[launcher.entry]]
name = "Конфіг Tessel"
exec = "%APPDATA%\\tessel\\config.toml"
keywords = ["settings", "налаштування"]

[[launcher.entry]]
name = "Пошта"
exec = "https://mail.google.com"
icon = "\uE715"

[[launcher.entry]]
name = "Hosts"
exec = "notepad.exe"
args = "C:\\Windows\\System32\\drivers\\etc\\hosts"
admin = true
```

## Дії на Enter

Для кожного виду елемента можна задати, що роблять Enter, Ctrl+Enter, Shift+Enter і
Ctrl+Shift+Enter:

```toml
[launcher.actions.folder]
enter = "open"
ctrl_enter = "exec:code \"{path}\""
shift_enter = "copy"
ctrl_shift_enter = "terminal"
```

Види: `app` (програми й закріплені Start), `window`, `calc`, `run` (`> команда` і префікси
`exec`), `web`, `folder`, `file` (файли з вкладок-тек), `entry`, `script` (рядки скриптів).

Дії:

| Дія | Що робить |
|---|---|
| `open` | Запустити / відкрити; для вікна — перейти до нього; для рядка скрипту — вибрати (скрипт запускається знову); для калькулятора — копіювати. |
| `admin` | Запустити від адміністратора (для вікон, пошуку, тек — як `open`). |
| `copy` | Копіювати: шлях (теки, файли), результат (калькулятор), URL, команду; для програм і вікон — назву. |
| `terminal` | Windows Terminal у теці елемента (для файлу — у його теці); де теки немає — `open`. |
| `reveal` | Показати в Провіднику (виділити файл / теку). |
| `none` | Нічого. |
| `exec:КОМАНДА` | Виконати команду з підстановками `{path}` (шлях / ціль), `{name}` (назва), `{q}` (запит), `{data}` (дані рядка скрипту). |

Типові дії (так лаунчер працював і раніше):

| Вид | Enter | Ctrl+Enter | Shift+Enter | Ctrl+Shift+Enter |
|---|---|---|---|---|
| app, run, entry | open | open | open | admin |
| window, web, script | open | open | open | open |
| calc | copy | copy | copy | copy |
| folder | open | terminal | copy | terminal |
| file | open | reveal | copy | admin |

Запис з `admin = true` запускається від адміністратора й на звичайний Enter.

`[launcher.actions.<вид>]` діє в усіх вкладках. Щоб змінити дії лише в одній вкладці (і у
вбудованій теж), задайте `actions` у її `[[launcher.tab]]` — див. [Власні вкладки](#власні-вкладки).

## Власні вкладки

`[[launcher.tab]]` — окрема вкладка з власним джерелом. Джерело визначається ключами:
`script` → скрипт; інакше `dirs` → вміст тек; інакше — лише записи (`entries` і
`[[launcher.entry]]` з `tab = "<name>"`).

Спільні ключі:

| Ключ | Типово | Опис |
|---|---|---|
| `name` | — (обов'язково) | Ідентифікатор (на нього посилаються `tabs`, `default_tab`, `entry.tab`, `prefix.tab`), без урахування регістру. |
| `title` | `name` | Підпис на вкладці. |
| `icon` | за джерелом | Гліф вкладки (Segoe Fluent Icons), напр. `"\uE8B7"`. |
| `prompt` | `"❯"` | Символ (або короткий текст) перед рядком вводу. |
| `placeholder` | за джерелом | Підказка в порожньому рядку вводу. |
| `footer` | за джерелом | Підказка внизу. |
| `actions` | `{}` | Дії для елементів лише цієї вкладки, поверх `[launcher.actions]`: `actions = { folder = { enter = "exec:code \"{path}\"" } }`. |

Рядок вводу у власній вкладці — фільтр (той самий нечіткий пошук, що й для програм).

### Вкладка з тек

| Ключ | Типово | Опис |
|---|---|---|
| `dirs` | `[]` | Теки, вміст яких показувати (`%VAR%`, `~` розкриваються). |
| `depth` | `1` | Глибина: 1 — лише безпосередній вміст, 2 — і вміст підтек… У посилання (junction, symlink) не заходить. |
| `show` | `"dirs"` | `"dirs"` — теки, `"files"` — файли, `"all"` — і те, й інше. |
| `pattern` | `""` | Шаблон імені з `*` і `?`; кілька — через `;` (`"*.ps1;*.cmd"`). Порожньо — усі. |
| `exclude` | `[]` | Імена / шаблони тек і файлів, які пропускати (і не заходити всередину). |
| `hidden` | `false` | Показувати приховані й системні. |
| `entries` | `[]` | Додаткові записи (як `[[launcher.entry]]`). |

Вміст читається у фоні (до 5000 елементів) і кешується на 30 с; поки читається, видно
«завантаження…». Теки — вид `folder`, файли — вид `file` (див. дії).

### Вкладка із записів

Лише `entries = [ … ]` (вбудовані таблиці) та/або `[[launcher.entry]]` з `tab = "<name>"`.

### Вкладка-скрипт (як script mode у rofi)

| Ключ | Типово | Опис |
|---|---|---|
| `script` | — | Команда: `"powershell -NoProfile -File C:\\x.ps1"`, `"python C:\\x.py"`, або просто шлях до `.ps1` / `.cmd` / `.bat` (запуститься через PowerShell / cmd). |
| `timeout_ms` | `5000` | Скільки чекати на скрипт; довше — процес завершується, у лаунчері видно помилку. |
| `cwd` | профіль користувача | Робоча тека скрипту. |

Як це працює:

1. Коли вкладка відкривається, скрипт запускається (без вікна, у фоні). Поки він працює, видно
   «завантаження…».
2. Скрипт друкує по рядку на елемент:
   - `текст` або `текст<TAB>підпис<TAB>іконка<TAB>дані` (усе після тексту — необов'язкове);
   - або JSON-рядок: `{"text": "…", "sub": "…", "icon": "…", "data": "…", "exec": "…"}`
     (замість `text` можна `name` / `title`, замість `sub` — `subtitle` / `description`).
3. Коли рядок вибрано (Enter), скрипт запускається **знову** з середовищем:

   | Змінна | Значення |
   |---|---|
   | `TESSEL_RETV` | `0` — перший запуск, `1` — вибрано рядок, `2` — введено свій текст |
   | `TESSEL_SELECTION` | текст вибраного рядка (або введений текст) |
   | `TESSEL_DATA` | `data` вибраного рядка |
   | `TESSEL_QUERY` | що було в рядку вводу |
   | `TESSEL_TAB` | `name` вкладки |

   Новий вивід — новий список (заглиблення; Backspace у порожньому рядку — назад). Порожній
   вивід — лаунчер закривається (дію виконано).
4. Якщо в JSON-рядку є `exec`, вибір цього рядка просто виконує команду (скрипт не перезапускається).
5. Enter, коли фільтр нічого не знайшов, надсилає введений текст (`TESSEL_RETV=2`).

Вивід читається як UTF-8 (з BOM чи без), інакше — у кодовій сторінці консолі (OEM, напр. 866).
У PowerShell-скриптах найпростіше на початку написати
`[Console]::OutputEncoding = [Text.Encoding]::UTF8`; сам `.ps1` з кирилицею для Windows
PowerShell 5.1 зберігайте як UTF-8 **з BOM**. Python отримує `PYTHONIOENCODING=utf-8`.
Помилки скрипту (код виходу ≠ 0 і stderr) пишуться в лог оболонки.

## Пошук папок: виключення і диски

Індекс папок живе в ядрі (`tessel.exe`), тож ці ключі читає ядро:

```toml
[launcher.folders]
exclude = ["node_modules", ".git", "*.tmp", "D:\\Games"]
drives = ["C", "D"]
```

| Ключ | Типово | Опис |
|---|---|---|
| `exclude` | `[]` | Не показувати: ім'я або шаблон (`*`, `?`) — будь-яка тека з такою назвою і все всередині; шлях (з `\` або `:`) — ця тека і все в ній. Без урахування регістру. Застосовується одразу (ядро перечитує конфіг сам). |
| `drives` | `[]` | Індексувати лише ці диски (`"C"`, `"D:"`, `"D:\\"`). Порожньо — усі NTFS-диски. Зміна — після перезапуску Tessel. |

## Вигляд: `[style.launcher]`

Розміри — у px при масштабі 100% (множаться на масштаб монітора). Кольори — токени теми
(`"accent"`, `"ink_dim"`, `"panel_top"`…), токен з прозорістю (`"accent@0.5"`) або `"#rrggbb[aa]"`.
Заливки (`Fill`) — один колір, список кольорів рівномірно (`["accent3", "accent"]`), зупинки
(`[[0.0, "accent@0.16"], [1.0, "accent@0.02"]]`) або градієнт теми (`"grad:accent"`).
Шрифти — `{ family = "sans" | "mono" | "display" | "icons" | "Назва", size = 14, weight = 500, italic = false }`;
незадані поля беруться з базового шрифту теми.

### Геометрія

| Ключ | Типово | Опис |
|---|---|---|
| `width` | `680` | Ширина вікна. |
| `rows` | `8` | Скільки рядків списку видно. |
| `row_height` | `48` | Висота рядка. |
| `head_height` | `60` | Висота рядка вводу. |
| `tabs_height` | `34` | Висота смуги вкладок. |
| `footer_height` | `30` | Висота підказки внизу. |
| `top` | `0.2` | Відступ від верху монітора — частка висоти. |
| `start_top` | `0.12` | Те саме для вкладки «Start». |
| `cut` | розмір `cut` теми (14) | Зрізаний кут панелі; `0` — прямі кути. |
| `radius` | `0` | > 0 — заокруглені кути замість зрізаних. |
| `border_width` | `1` | Товщина рамки; `0` — без рамки. |
| `icon_size` | `30` | Розмір іконки в рядку. |
| `selection_bar_width` | `3` | Ширина смужки ліворуч від вибраного рядка. |

### Кольори

| Ключ | Типово | Що фарбує |
|---|---|---|
| `panel` | `["panel_top", "panel_bottom"]` | Фон панелі (вертикальний градієнт). |
| `border` | `"line2"` | Рамка панелі. |
| `accent` | `"accent"` | Символ рядка вводу, курсор, «↵». |
| `head_line` | `"grad:accent"` | Смуга під рядком вводу (горизонтальний градієнт). |
| `text` | `"ink"` | Назви. |
| `text_selected` | `"white"` | Назва вибраного рядка. |
| `dim` | `"ink_dim"` | Підписи, повідомлення. |
| `hint` | `"ink_faint"` | Підказки, лічильник, порожній рядок вводу. |
| `separator` | `"line"` | Лінія над підказкою внизу. |
| `status` | `"warn"` | Повідомлення про стан (індексація, помилка скрипту). |
| `selection` | `[[0, "accent@0.16"], [1, "accent@0.02"]]` | Підсвітка вибраного рядка. |
| `selection_bar` | `"accent"` | Смужка вибраного рядка. |
| `selection_glow` | немає | Світіння за іконкою вибраного рядка. |
| `selection_mark` | `"↵"` | Знак праворуч від вибраного рядка. |
| `wave`, `frame` | немає | Орнаменти: XMB-хвиля і рамка з ромбами, див. [theme.md](theme.md#орнаменти-wave-і-frame). |
| `tab_active` | `[[0, "accent@0.16"], [1, "accent@0.05"]]` | Фон активної вкладки. |
| `tab_underline` | `"accent"` | Лінія під активною вкладкою. |
| `tab_text` / `tab_text_active` | `"ink_dim"` / `"white"` | Назви вкладок. |
| `tab_icon` / `tab_icon_active` | `"ink_faint"` / `"accent"` | Гліфи вкладок. |
| `glyph_colors` | див. нижче | Кольори гліфів (коли немає іконки) за видом: `calc`, `run`, `entry`, `script` — `"accent"`; `web` — `"accent2"`; `folder` — `"warn"`; `file`, `app` — `"ink_dim"`. Напр. `glyph_colors = { folder = "accent3" }`. |

### Шрифти

| Ключ | Типово |
|---|---|
| `font_prompt` | display 15 / 400 |
| `font_query` | sans 19 / 500 |
| `font_title` | sans 14.5 / 500 |
| `font_subtitle` | mono 9.5 / 400 |
| `font_tab` | sans 12.5 / 600 |
| `font_tab_icon` | icons 13 / 400 |
| `font_footer` | mono 9 / 500 |
| `font_counter` | mono 9.5 / 500 |
| `font_glyph` | icons 18 / 400 |

### Що показувати

| Ключ | Типово | Опис |
|---|---|---|
| `show_icons` | `true` | Іконки (і місце під них). |
| `show_subtitles` | `true` | Підписи під назвами (без них назва по центру рядка). |
| `show_footer` | `true` | Підказка внизу. |
| `show_tabs` | `true` | Смуга вкладок (перемикання — Ctrl+Tab і далі працює). |
| `show_counter` | `true` | Лічильник результатів праворуч. |
| `prompt` | `"❯"` | Символ рядка вводу. |
| `prompts` | `{}` | Символи для окремих вкладок за id: `prompts = { start = "★", projects = "P" }`. Для «Папок» типово `"/"`. (`prompt` у `[[launcher.tab]]` важливіший.) |
| `fade_from` | `60` | Плавна поява: початкова непрозорість (0…255). |
| `fade_step` | `65` | Крок непрозорості кожні 12 мс; `0` — без анімації. |

### Вкладка «Start»

| Ключ | Типово |
|---|---|
| `start_height` | `560` — висота області |
| `start_columns` | `6` — стовпців у сітці закріплених |
| `start_cell_height` | `86` — висота клітинки сітки |
| `start_row_height` | `40` — висота рядка списку |
| `start_icon` / `start_list_icon` | `36` / `26` — іконки в сітці / списку |
| `start_selection` | `[[0, "accent@0.18"], [1, "accent@0.05"]]` |
| `start_selection_border` | `"accent@0.6"` |
| `start_scrollbar` | `"accent@0.5"` |
| `font_start_name` | sans 11.5 / 500 |
| `font_start_item` | sans 13.5 / 500 |
| `font_start_header` | mono 9.5 / 600 |
| `font_start_letter` | display 10 / 400 |

Приклад — компактний лаунчер без вкладок, з заокругленими кутами:

```toml
[style.launcher]
width = 560
rows = 10
row_height = 36
show_subtitles = false
show_tabs = false
radius = 10
icon_size = 22
selection = "accent@0.12"
font_title = { size = 13 }
```

## tessel-dmenu

`tessel-dmenu.exe` — окрема консольна програма поруч із `tessel.exe`. Читає рядки зі stdin,
показує вікно в стилі лаунчера (та сама тема й `[style.launcher]`) і друкує вибраний рядок у
stdout. Працює й без запущеного Tessel; має власний клас вікна (`TesselDmenu`), тож не заважає
лаунчеру.

```
tessel-dmenu [-p ТЕКСТ] [-l N] [--placeholder ТЕКСТ] [-i] [--allow-custom] [--utf8]
```

| Параметр | Опис |
|---|---|
| `-p`, `--prompt ТЕКСТ` | Текст / символ перед рядком вводу (типово — `prompt` стилю). |
| `-l`, `--lines N` | Скільки рядків видно (1…40; типово — `rows` стилю). |
| `--placeholder ТЕКСТ` | Підказка в порожньому рядку вводу. |
| `-i`, `--index` | Друкувати номер вибраного рядка (з 0) у вхідних даних, а не текст. |
| `--allow-custom` | Дозволити свій текст: Ctrl+Enter — завжди введений текст, Enter — коли нічого не знайдено. Свій текст друкується як є (і з `-i`). |
| `--utf8` | Завжди писати UTF-8. Типово, якщо stdout — канал, текст пишеться в кодовій сторінці консолі (так його правильно читає PowerShell). |
| `-h`, `--help` | Довідка. |

Код виходу: `0` — вибрано, `1` — Esc / клік поза вікном / порожній вхід, `2` — помилка
(невідомий параметр, не створилось вікно). Порожні рядки входу пропускаються. Фільтр — той
самий нечіткий пошук, що в лаунчері, плюс звичайний пошук підрядка.

Кодування входу: UTF-8, інакше кодова сторінка консолі. PowerShell 7 передає UTF-8 сам; у
Windows PowerShell 5.1 перед викликом варто виконати
`$OutputEncoding = [Console]::OutputEncoding = [Text.Encoding]::UTF8`.

Приклади (PowerShell):

```powershell
# вибрати гілку git і перейти на неї
$b = git branch --format='%(refname:short)' | tessel-dmenu -p "гілка"
if ($LASTEXITCODE -eq 0) { git switch $b }

# відкрити один із нещодавніх файлів
$f = Get-ChildItem ~\Documents -File | Sort-Object LastWriteTime -Descending |
     Select-Object -First 50 -ExpandProperty FullName | tessel-dmenu -p "файл" -l 12
if ($f) { Invoke-Item $f }

# номер замість тексту
$i = "Так", "Ні", "Не знаю" | tessel-dmenu -i -p "?"

# свій текст: вибрати зі списку або ввести нове
$tag = "bug", "feature", "docs" | tessel-dmenu --allow-custom --placeholder "мітка або нова"

# питання без списку (stdin — консоль, тож нічого не читається)
$name = tessel-dmenu --allow-custom -p "Ім'я:" --placeholder "введи й натисни Enter"
```

З cmd: `dir /b | tessel-dmenu -p "файл"`. Повісити на клавішу — через `[keys]`:
`"alt+shift+b" = "exec pwsh -NoProfile -File C:\\scripts\\branch.ps1"`.

## Приклади

### Вкладка «Проєкти»

```toml
[[launcher.tab]]
name = "projects"
title = "Проєкти"
icon = "\uE8B7"
dirs = ["D:\\04_Projects", "~\\source\\repos"]
depth = 1
show = "dirs"
exclude = [".*", "node_modules"]
placeholder = "проєкт…"
footer = "↵ VS Code   Ctrl+↵ термінал   Shift+↵ шлях   Esc"
# лише в цій вкладці: Enter — VS Code (у «Папках» Enter і далі відкриває Провідник)
actions = { folder = { enter = "exec:code \"{path}\"" } }

[[launcher.prefix]]
key = "p"
tab = "projects"
```

### Вкладка зі скриптами (`*.ps1` з теки)

```toml
[[launcher.tab]]
name = "scripts"
title = "Скрипти"
icon = "\uE756"
dirs = ["~\\scripts"]
show = "files"
pattern = "*.ps1;*.cmd;*.py"
```

### Вкладка-скрипт «Живлення»

`config.toml`:

```toml
[[launcher.tab]]
name = "power"
title = "Живлення"
icon = "\uE7E8"
script = "~\\scripts\\power.ps1"
```

`~\scripts\power.ps1` (UTF-8 з BOM):

```powershell
[Console]::OutputEncoding = [Text.Encoding]::UTF8
switch ($env:TESSEL_DATA) {
    "lock"     { rundll32.exe "user32.dll,LockWorkStation"; exit }
    "sleep"    { Add-Type -AssemblyName System.Windows.Forms
                 [System.Windows.Forms.Application]::SetSuspendState('Suspend', $false, $false); exit }
    "restart"  { shutdown.exe /r /t 0; exit }
    "shutdown" { shutdown.exe /s /t 0; exit }
}
# перший запуск: список (текст, підпис, гліф, дані); [char] — бо `u{…} є лише в PowerShell 7
"Заблокувати`tWin+L`t$([char]0xE72E)`tlock"
"Сон`t`t$([char]0xE708)`tsleep"
"Перезавантажити`t`t$([char]0xE777)`trestart"
"Вимкнути`t`t$([char]0xE7E8)`tshutdown"
```

Після вибору скрипт нічого не друкує — лаунчер закривається.

### Скрипт із заглибленням: процеси

```powershell
[Console]::OutputEncoding = [Text.Encoding]::UTF8
if ($env:TESSEL_RETV -eq "0") {
    Get-Process | Sort-Object WorkingSet64 -Descending | Select-Object -First 200 | ForEach-Object {
        @{ text = $_.ProcessName; sub = "PID $($_.Id) · $([math]::Round($_.WorkingSet64 / 1MB)) МБ"; data = "pid:$($_.Id)" } |
            ConvertTo-Json -Compress
    }
    exit
}
if ($env:TESSEL_DATA -like "pid:*") {
    $id = $env:TESSEL_DATA.Substring(4)
    @{ text = "Завершити"; data = "kill:$id" } | ConvertTo-Json -Compress
    @{ text = "Копіювати PID"; data = "copy:$id" } | ConvertTo-Json -Compress
    exit
}
if ($env:TESSEL_DATA -like "kill:*") { Stop-Process -Id $env:TESSEL_DATA.Substring(5) -Force }
if ($env:TESSEL_DATA -like "copy:*") { Set-Clipboard $env:TESSEL_DATA.Substring(5) }
```

```toml
[[launcher.tab]]
name = "proc"
title = "Процеси"
script = "~\\scripts\\proc.ps1"
timeout_ms = 8000
```

Backspace у порожньому рядку повертає зі списку дій до списку процесів.

### Вкладка із записів: сервери

```toml
[[launcher.tab]]
name = "ssh"
title = "Сервери"
icon = "\uE968"
entries = [
    { name = "prod", exec = "wt.exe ssh admin@prod.example.com", sub = "prod.example.com" },
    { name = "stage", exec = "wt.exe ssh admin@stage.example.com", keywords = ["test"] },
]
```

### Лише свої вкладки, відкривати одразу «Проєкти»

```toml
[launcher]
tabs = ["projects", "apps", "folders"]
default_tab = "projects"
```
