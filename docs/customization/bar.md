# Бар

Бар — смуга зверху (або знизу) кожного монітора в `tessel-shell`. Він складається з **модулів**
(як у waybar): вбудованих (воркспейси, годинник, процесор…) і **власних** — будь-який скрипт, що
друкує текст чи JSON. Увесь вигляд задається стилем `[style.bar]`; без нього бар виглядає рівно так,
як до появи налаштувань.

Конфіг — `%APPDATA%\tessel\config.toml`. Зміни підхоплюються самі (за ~2 с) або по Alt+Shift+R.
Помилка в налаштуваннях бару ніколи не ламає оболонку: зламане поле чи модуль дає попередження в
лозі (`%LOCALAPPDATA%\tessel\tessel-shell.log`), а замість нього береться типове значення.

Зміст:

1. [Розкладка: `[bar]`](#розкладка-bar)
2. [Монітори](#монітори)
3. [Налаштування модуля: `[bar.module.<назва>]`](#налаштування-модуля)
4. [Вбудовані модулі](#вбудовані-модулі)
5. [Власні модулі (скрипти)](#власні-модулі-скрипти)
6. [Дії (кліки й колесо)](#дії)
7. [Рядки формату](#рядки-формату)
8. [Стани](#стани)
9. [Іконки](#іконки)
10. [Вигляд модуля (поля `Look`)](#вигляд-модуля)
11. [Стиль панелі: `[style.bar]`](#стиль-панелі-stylebar)
12. [Приклади](#приклади)

---

## Розкладка: `[bar]`

```toml
[bar]
enabled = true          # бар узагалі
tray = true             # іконки трею (лише на основному моніторі)
tray_max = 8            # скільки іконок видно; решта — під «⌃»
monitors = "all"        # див. «Монітори»
left   = ["logo", "workspaces", "scratchpad"]
center = ["title"]
right  = ["tray", "cpu", "mem", "battery", "net", "volume", "kbd", "clock", "barcode"]
```

| Ключ | Тип | Типово | Що робить |
|---|---|---|---|
| `enabled` | bool | `true` | Показувати бар. |
| `tray` | bool | `true` | Іконки трею в модулі `tray`. |
| `tray_max` | число | `8` | Скільки іконок трею видно; решта ховається під «⌃». |
| `monitors` | рядок / число / список | `"all"` | На яких моніторах бар. |
| `left`, `center`, `right` | список назв | див. вище | Модулі в трьох групах. Порядок — зліва направо. |
| `monitor` | таблиця | — | Перевизначення для окремих моніторів. |
| `module` | таблиця | — | Налаштування модулів: `[bar.module.<назва>]`. |

Назва модуля в списку — це або тип (`"cpu"`), або тип із позначкою (`"clock#utc"` — другий
годинник зі своїми налаштуваннями), або `"custom/<назва>"` (скрипт), або будь-яка назва з
`type = "…"` у її `[bar.module.<назва>]`. Невідома назва пропускається з попередженням.

Групи розкладаються так: ліва — від лівого краю, права — від правого (справа наліво), центр —
посередині, але ніколи не налазить на бічні групи. Заголовок (`title`) стискається першим, а
модулі правої групи з `priority` ховаються, коли місця бракує (менше число — важливіше).

## Монітори

```toml
[bar]
monitors = ["primary", 2]       # або "all", "primary", 3, "DISPLAY2"

[bar.monitor."2"]               # другий монітор: інший набір справа
right = ["cpu", "mem", "clock"]

[bar.monitor.DISPLAY3]          # без бару на DISPLAY3
enabled = false
```

Або списком, з явним `match` (у одному конфігу — щось одне: таблиця або список):

```toml
[[bar.monitor]]
match = "secondary"
left = ["workspaces"]
```

Шаблон монітора: `"all"` (або `"*"`), `"primary"`, `"secondary"` (усі, крім основного), номер
`1…` (порядок, у якому Windows перелічує монітори) або ім'я пристрою (`"DISPLAY2"`,
`"\\.\DISPLAY2"`, без різниці регістру). Ключі перевизначення: `match`, `enabled`, `left`,
`center`, `right`; задані списки замінюють загальні, решта береться з `[bar]`. Якщо монітору
підходить кілька перевизначень — застосовуються всі по черзі.

## Налаштування модуля

```toml
[bar.module.cpu]
format = "{usage}%"
states = { warning = 70, critical = 90 }
on_click = "exec taskmgr.exe"
color = "ink"
[bar.module.cpu.state.critical]
color = "crit"
```

Поведінка:

| Ключ | Тип | Що робить |
|---|---|---|
| `type` | рядок | Тип модуля, якщо назва інша (`type = "clock"` для `"my-clock"`). |
| `format` | рядок | Що показувати (див. [рядки формату](#рядки-формату); у годинника — strftime). |
| `label` | рядок | Дрібний підпис перед значенням (`"CPU"`); теж підтримує `{заповнювачі}`. |
| `tooltip` | рядок | Підказка під мишею (див. нижче). |
| `interval` | секунди | Як часто оновлювати: скрипти, `disk`, `gpu`, `media`. |
| `on_click`, `on_right_click`, `on_middle_click` | дія | Що робити по кліку (див. [дії](#дії)). |
| `on_scroll_up`, `on_scroll_down` | дія | Що робити колесом. |
| `states` | `{ стан = поріг }` | Пороги станів за відсотком (див. [стани](#стани)). |
| `meter` | bool | Шкала-смужка з відсотком (cpu, mem, battery, disk, gpu, custom). |
| `min_monitor_width` | px | Ховати модуль на моніторах, вужчих за це (px при 100%). |
| `format_icons` | список | Іконки за рівнем 0–100 (гучність, батарея, скрипт з `percentage`…). |
| `hidden` | bool | Сховати модуль (корисно в станах). |
| `priority` | 0–255 | Лише права група: хто зникає першим, коли тісно (більше — раніше). |

Підказка: окремого спливного вікна немає — поки миша над модулем з `tooltip`, текст підказки
показується **на місці заголовка вікна** в центрі бару (багаторядкова — через « · »). Якщо модуля
`title` у розкладці немає, підказки не видно. Іконки трею так само показують свою назву.

Ключі можна писати й через дефіс, як у waybar (`on-click`, `format-icons`). Невідомий ключ
(одруківка) дає попередження в лозі й пропускається; ключ із невірним типом значення — теж, решта
налаштувань модуля діє.

Решта ключів — вигляд модуля, див. [поля `Look`](#вигляд-модуля). Вони пишуться прямо в
`[bar.module.<назва>]`, а для станів — у `[bar.module.<назва>.state.<стан>]`.

## Вбудовані модулі

У дужках — заповнювачі для `format` / `label` / `tooltip`, далі — стани (класи), які модуль ставить
сам, і типові дії.

| Модуль | Заповнювачі | Стани | Типові дії та налаштування |
|---|---|---|---|
| `logo` | — | `normal`, `pause` (Tessel на паузі), `game` (ігровий режим) | клік — лаунчер, правий — меню «Пуск», колесо — воркспейси. `icon` замінює ромб гліфом/PNG. |
| `workspaces` | `{index}`, `{roman}` (I…IX), `{name}`, `{windows}` | на кожну клітинку: `empty`/`occupied`, `visible` (видно на іншому моніторі), `focused` | клік — `workspace {index}`, колесо — попередній/наступний. Ключі: `format` (типово `"{index:02}"`), `names`, `icons`, `show_empty`. |
| `scratchpad` | `{count}` | `shown` | Видно лише коли є сховані вікна; клік — `scratchpad`. Типово `"S·{count}"`. |
| `title` | `{title}`, `{app}` (exe без `.exe`) | — | `max_width` ≤ 1 — частка ширини панелі (типово `0.42`); `icon_size = 0` — без іконки вікна. |
| `tray` | — | — | Іконки трею: `icon_size`, `spacing`, `border` (риска зліва), `icon_color` (колір «⌃»). Лише на основному моніторі. |
| `cpu` | `{usage}` | за `states` (типово `warning = 85`) | `meter = true`, клік — диспетчер задач. |
| `mem` | `{percentage}`, `{used}`, `{total}`, `{avail}` | за `states` (типово `warning = 85`) | `meter = true`, клік — диспетчер задач. |
| `net` | `{down}`, `{up}` | `wifi`, `wired`, `disconnected` | Іконка за станом; без мережі — `OFF`. Клік — швидкі налаштування (Win+A). |
| `volume` | `{volume}` | `silent` (0%), `muted`, `unavailable` | Іконка за рівнем з `format_icons`; клік — Win+A; правий/середній — без звуку; колесо — ±`step` % (типово 2). |
| `kbd` | `{lang}` | — | Мова розкладки; клік — перемкнути (Win+Space). |
| `battery` | `{capacity}` | `charging` / `discharging`; пороги — **«не більше»** (типово `critical = 15`) | Немає батареї — модуль схований. `meter = true`. |
| `clock` | strftime (див. нижче) | — | `format` (`"%H:%M"`), `format_date` (`"%a, %-d %b"`, другий рядок, порожньо — без нього), `lang` (`"uk"`/`"en"`), `tooltip` теж strftime. Клік — центр сповіщень (Win+N). |
| `disk` | `{free}`, `{total}`, `{used}`, `{used_pct}`, `{free_pct}`, `{path}` | за `states` від зайнятого % (типово `warning = 90`) | `path` (типово `"C:\\"`), `interval` 30 с. Опитується у фоні — «сонний» мережевий диск не гальмує бар. |
| `gpu` | `{util}`, `{mem_util}`, `{temp}`, `{mem_used}`, `{mem_total}`, `{mem_pct}`, `{name}` | за `states` від `{util}` (типово `warning = 85`) | Лише NVIDIA (nvml.dll з драйвера); інакше модуль схований. `device` (0…), `interval` 2 с. |
| `media` | `{title}`, `{artist}`, `{album}`, `{app}`, `{song}` («виконавець — назва»), `{status}` | `playing`, `paused` | Що грає (Windows SMTC: браузери, Spotify, плеєри). Клік — пауза/грати, правий — далі, колесо — назад/далі. `hide_paused`, `max_width` (типово 260), `interval` 2 с. |
| `text` | — | — | Просто текст: `format`, `label`, `icon`; дії — які задасте. |
| `spacer` | — | — | Порожнє місце `min_width` (типово 12 px). |
| `separator` | — | — | Вертикальна риска кольору `border`. |
| `barcode` | — | — | Прикраса «штрихкод» (лише на моніторах від 1400 px). |
| `custom/<назва>` | `{text}`, `{alt}`, `{tooltip}`, `{percentage}` | `class` зі скрипта + за `states` від `percentage` | Див. [власні модулі](#власні-модулі-скрипти). |

Синоніми типів: `memory` = `mem`, `network` = `net`, `audio`/`pulseaudio` = `volume`,
`lang`/`language`/`keyboard` = `kbd`, `window` = `title`, `scratch` = `scratchpad`,
`mpris` = `media`, `label` = `text`, `sep` = `separator`.

Процесор, пам'ять, мережа, гучність і мова оновлюються спільним опитуванням оболонки (0,25–2 с);
`interval` для них не діє.

### Воркспейси

```toml
[bar.module.workspaces]
format = "{name}"
show_empty = false                     # ховати порожні (поточний і видимі лишаються)
names = { "1" = "web", "2" = "code" }  # {name}; інакше — номер
icons = { "3" = "music", "4" = "U+E8BD" }
on_click = "workspace {index}"
on_right_click = "move-to-workspace {index}"
[bar.module.workspaces.state.focused]
color = "accent"
brackets = "accent"
```

Кожна клітинка має свій вигляд за станами `empty` / `occupied` / `visible` / `focused`
(пізніші перемагають). Іконка клітинки — з `icons`, інакше з `icon` модуля чи стану; з іконкою
текст з `format` малюється праворуч від неї (порожній `format` — лише іконка). `{index}` у дії
замінюється номером клітинки, на якій клікнули.

### Годинник: strftime

`%H %M %S` — години/хвилини/секунди, `%I %p` — 12-годинний формат і AM/PM, `%d` — день,
`%e` — день з пробілом, `%m` — місяць числом, `%y %Y` — рік, `%a %A` — день тижня коротко/повністю,
`%b %B` — місяць коротко/повністю, `%q` — місяць у родовому відмінку («грудня»), `%j` — день року,
`%u` (1–7, пн = 1) і `%w` (0–6, нд = 0), `%%` — знак відсотка, `%n` — новий рядок.
`%-d`, `%-H`… — без нуля попереду. Назви — українською (`ПН`, `ГРУ`, `понеділок`); `lang = "en"` —
англійською.

```toml
[bar.module.clock]
format = "%H:%M:%S"
format_date = "%A, %-d %q"
tooltip = "%-d %B %Y, %j-й день року"

[bar.module."clock#utc"]   # другий годинник (лише формат; час місцевий)
format = "%-I:%M %p"
format_date = ""
lang = "en"
```

## Власні модулі (скрипти)

Модуль `custom/<назва>` запускає команду і показує її вивід.

```toml
[bar]
right = ["custom/miner", "tray", "cpu", "mem", "clock"]

[bar.module."custom/miner"]
exec = "powershell -NoProfile -ExecutionPolicy Bypass -File scripts\\miner.ps1"
return = "json"          # "text" (типово) або "json"
mode = "interval"        # "interval" (типово) або "stream"
interval = 10            # с між запусками; 0 — один раз (і після кліків)
timeout = 10             # с: довше — процес убивається
restart_max = 60         # stream: найдовша пауза між перезапусками, с
format = "{text}"
states = { warning = 70, critical = 90 }   # від percentage
meter = true
on_click = "exec notepad.exe scripts\\miner.ps1"
```

| Ключ | Типово | Що робить |
|---|---|---|
| `exec` | — (обов'язково) | Команда. Виконується як `cmd.exe /D /S /C "<exec>"` **без вікна**, у папці конфігу (`%APPDATA%\tessel`), зі змінною `TESSEL_MODULE=<назва>`. |
| `mode` | `"interval"` | `interval` — запуск раз на `interval` с, увесь вивід — одне оновлення. `stream` — процес живе постійно, кожен рядок виводу — оновлення. |
| `return` | `"text"` | Формат виводу: `text` або `json`. |
| `interval` | `5` | Секунди між запусками (не менше 0,5). `0` — лише один раз і після кліків по модулю. |
| `timeout` | `10` | Найдовший запуск у режимі `interval`, с; довше — дерево процесів убивається. |
| `restart_max` | `60` | `stream`: якщо скрипт завершився, перезапуск через 1, 2, 4… с, але не довше за це. Скрипт, що пропрацював понад 30 с, перезапускається через 1 с. |

**Вивід `text`**: 1-й рядок — текст, 2-й — підказка, 3-й — класи через пробіл (як у waybar).
У режимі `stream` кожен рядок — лише текст.

**Вивід `json`** — один об'єкт (у `stream` — один об'єкт **на рядок**):

```json
{"text": "61 MH/s", "tooltip": "2 GPU, 140 Вт", "class": ["ok"], "percentage": 61,
 "icon": "flash", "color": "#7fe9ff", "alt": "mining"}
```

| Поле | Що робить |
|---|---|
| `text` | Значення: `{text}` у `format`. Число теж годиться. |
| `tooltip` | Підказка (якщо в конфігу немає своєї `tooltip`). |
| `class` | Рядок або список: стани модуля → `[bar.module."custom/…".state.<клас>]`. |
| `percentage` | 0–100: шкала (`meter = true`), `format_icons`, пороги `states`, `{percentage}`. |
| `icon` | Іконка (як у конфігу: гліф, назва, `U+E774`, шлях до PNG). |
| `color` | Колір значення: токен теми (`"warn"`) або `"#rrggbb"`. |
| `alt` | Довільний рядок для `{alt}`. |

Порожній вивід ховає модуль (якщо в нього немає `label` чи `icon`). Вивід, що не розібрався як JSON, показується як «⚠» з класом
`error` і текстом помилки в підказці (і одним попередженням у лозі).

Деталі запуску:

- Вивід читається як UTF-8; якщо це не UTF-8 — як OEM-кодування консолі (`cp866`).
  Для PowerShell 5 краще явно ввімкнути UTF-8 (див. приклад нижче). stderr ігнорується;
  читається не більше 1 МБ.
- Кожен запуск — у власному Job Object: тайм-аут, зміна конфігу чи вихід оболонки вбивають
  **усе дерево** процесів скрипта, а не лише `cmd.exe`.
- Скрипти працюють у фонових потоках: повільний чи завислий скрипт ніколи не гальмує бар.
- Після будь-якої дії по модулю (клік, колесо) скрипт одразу запускається знову, щоб показати
  новий стан; для дії `shell …` — після того, як вона завершиться.
- Зміна `exec`/`mode`/`interval`/… у конфігу перезапускає скрипт; модуль, прибраний з розкладки,
  зупиняється.

### Приклад: PowerShell-модуль з JSON

`%APPDATA%\tessel\scripts\ram.ps1`:

```powershell
# Друкує стан пам'яті для бару Tessel одним рядком JSON.
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$os = Get-CimInstance Win32_OperatingSystem
$total = $os.TotalVisibleMemorySize / 1MB
$free = $os.FreePhysicalMemory / 1MB
$pct = [math]::Round(100 * ($total - $free) / $total)
$top = Get-Process | Sort-Object WorkingSet64 -Descending | Select-Object -First 3 |
    ForEach-Object { "{0} {1:N0} МБ" -f $_.ProcessName, ($_.WorkingSet64 / 1MB) }
$class = if ($pct -ge 90) { "critical" } elseif ($pct -ge 75) { "warning" } else { "ok" }
@{
    text       = "{0:N1}/{1:N0}G" -f ($total - $free), $total
    tooltip    = "Найбільші: " + ($top -join ", ")
    percentage = $pct
    class      = $class
    icon       = "flash"
} | ConvertTo-Json -Compress
```

`config.toml`:

```toml
[bar]
right = ["custom/ram", "tray", "net", "volume", "kbd", "clock"]

[bar.module."custom/ram"]
exec = "powershell -NoProfile -ExecutionPolicy Bypass -File scripts\\ram.ps1"
return = "json"
interval = 5
timeout = 8
label = "RAM"
meter = true
on_click = "exec taskmgr.exe"
[bar.module."custom/ram".state.warning]
color = "warn"
[bar.module."custom/ram".state.critical]
color = "crit"
meter_fill = ["warn", "crit"]
```

### Приклад: потік (stream)

```toml
[bar.module."custom/ping"]
# кожну секунду — рядок із часом відповіді
exec = "ping -t 1.1.1.1"
mode = "stream"
format = "{text:.24}"
```

Для `stream` із JSON скрипт має друкувати кожен об'єкт одним рядком
(`ConvertTo-Json -Compress`) і не буферизувати вивід.

## Дії

Рядок дії в `on_click`, `on_right_click`, `on_middle_click`, `on_scroll_up`, `on_scroll_down`:

| Дія | Що робить |
|---|---|
| `"launcher"` | Показати / сховати лаунчер. |
| `"start"` | Меню «Пуск» (клавіша Win). |
| `"quick-settings"` | Швидкі налаштування (Win+A). |
| `"notifications"` | Центр сповіщень (Win+N). |
| `"switch-layout"` | Наступна розкладка клавіатури (Win+Space). |
| `"task-manager"` | Диспетчер задач. |
| `"volume-up [N]"`, `"volume-down [N]"` | Гучність ±N % (типово — `step` модуля, 2). |
| `"volume-mute"` | Вимкнути / увімкнути звук. |
| `"media-toggle"`, `"media-next"`, `"media-prev"` | Керування тим, що грає (SMTC). |
| `"tray-toggle"` | Показати / сховати зайві іконки трею. |
| `"keys win+shift+s"` | Натиснути комбінацію: `win`, `ctrl`, `shift`, `alt`, літери, цифри, `f1`–`f24`, `space`, `tab`, `enter`, `esc`, `backspace`, `delete`, стрілки, `home`, `end`, `pageup`, `pagedown`, `print`, `mute`, `play`. |
| `"exec <програма> [аргументи]"` | Запустити програму, файл, ярлик чи URL (видимо, без прав адміністратора). |
| `"shell <команда>"` | Виконати команду в прихованій консолі (`cmd.exe`), вивід ігнорується; понад 10 хв — убивається. Запущені нею програми (`start …`) живуть далі. |
| будь-яка команда Tessel | `"workspace next"`, `"workspace 3"`, `"scratchpad"`, `"focus left"`… — як у `[keys]`. |
| `""` або `"none"` | Нічого (вимкнути типову дію). |

Програму запускайте через `exec`: рядок без відомого слова вважається командою Tessel, і якщо
такої команди немає — дія ігнорується з попередженням у лозі.

## Рядки формату

`{ключ}` — підставити значення. Специфікатори після двокрапки:

| Запис | Результат |
|---|---|
| `{index:02}` | Доповнити нулями до 2 знаків: `03`. |
| `{usage:>3}` | Вирівняти праворуч до 3 символів: `  7`. |
| `{usage:<3}`, `{usage:3}` | Вирівняти ліворуч. |
| `{title:.20}` | Обрізати до 20 символів з «…». |
| `{title:>24.20}` | Разом: обрізати, потім вирівняти. |
| `{{`, `}}` | Фігурні дужки. |

Невідомий ключ лишається як є (`{nope}`), тож одруківку видно одразу.

## Стани

Стан — це клас модуля, від якого залежить вигляд. Його ставлять:

- сам модуль (`muted`, `charging`, `focused`, `disconnected`… — див. таблицю модулів);
- пороги `states` за відсотком: `states = { warning = 70, critical = 90 }` → стан — найвищий
  пройдений поріг. Для `battery` навпаки: найнижчий поріг, **не більший** за заряд
  (`{ warning = 30, critical = 15 }`);
- скрипт — полем `class`.

Вигляд стану накладається поверх вигляду модуля:

```toml
[bar.module.cpu.state.warning]
color = "warn"
[bar.module.cpu.state.critical]
color = "crit"
fill = "grad:accent"
[bar.module.media.state.paused]
hidden = true          # на паузі — сховати
```

Стани зі значеннями за порогами застосовуються першими, класи модуля — після них. У стані можна
задати будь-які поля вигляду, а також `format`, `label`, `icon`, `priority` і `hidden`.

Спільний вигляд стану для всіх модулів — у стилі: `[style.bar.state.critical]`.

## Іконки

Поле `icon` (і `icons`, `format_icons`, `icon` зі скрипта) приймає:

- гліф як є: `"\uE774"` (у TOML у подвійних лапках) або будь-який символ `"★"`;
- код: `"U+E774"` чи `"0xE774"`;
- коротку назву гліфа Segoe Fluent Icons:

  `add`, `airplane`, `battery`, `bell`, `bluetooth`, `brightness`, `calendar`, `camera`, `chat`,
  `check`, `clock`, `close`, `cloud`, `code`, `contact`, `delete`, `disk`, `display`, `document`,
  `download`, `edit`, `error`, `ethernet`, `flash`, `folder`, `game`, `globe`, `headphones`, `home`,
  `info`, `keyboard`, `link`, `location`, `lock`, `mail`, `microphone`, `moon`, `music`, `mute`,
  `next`, `no-network`, `pause`, `people`, `phone`, `pin`, `play`, `power`, `prev`, `print`,
  `refresh`, `save`, `search`, `settings`, `share`, `shield`, `speaker`, `star`, `sun`, `terminal`,
  `upload`, `user`, `video`, `volume`, `warning`, `web`, `wifi`;
- шлях до PNG (закінчується на `.png`): абсолютний або відносно папки конфігу
  (`"icons\\miner.png"`). PNG масштабується в квадрат `icon_size`.

`"none"` або `""` — без іконки. Гліфи малюються шрифтом `icon_font` (типово токен теми `icons` —
Segoe Fluent Icons).

`format_icons` — іконки за рівнем 0–100: перша — рівно для 0, решта ділять 1–100 порівну.
Для гучності типово `["\uE992", "\uE993", "\uE994", "\uE995"]`.

Яка іконка перемагає: іконка стану → іконка зі скрипта → за рівнем (`format_icons`) → `icon`.

## Вигляд модуля

Поля вигляду пишуться в `[bar.module.<назва>]` (конфіг), `[style.bar.module.<тип або назва>]`
(стиль) і в станах. Шари, від нижнього до верхнього:

1. вбудований вигляд типу модуля (поточний бар);
2. `[style.bar.state.<стан>]` — спільні стани;
3. `[style.bar.module.<тип>]`, потім `[style.bar.module.<назва>]` (для `clock#utc` тощо);
4. `[bar.module.<назва>]` з конфігу;
5. стани модуля (`…state.<стан>`) — у момент малювання.

Шрифти накладаються по полях: `font = { size = 13 }` міняє лише розмір.

Кольори — токени теми (`bg`, `bg2`, `line`, `line2`, `ink`, `ink_dim`, `ink_faint`, `accent`,
`accent2`, `accent3`, `warn`, `crit`, `white`, `black`), токен з прозорістю (`"accent@0.5"`) або
`"#rrggbb"` / `"#rrggbbaa"`. Заливка (`fill`, `bg`, `meter_fill`) — колір, список кольорів
(рівномірний градієнт), список `[[позиція, колір], …]` або `"grad:<назва>"` (градієнт теми:
`chrome`, `accent`).

| Поле | Тип | Що робить |
|---|---|---|
| `format`, `label`, `icon`, `priority`, `hidden` | | див. вище. |
| `color` | колір | Колір значення / тексту. |
| `fill` | заливка | Текст градієнтом (годинник: `"grad:chrome"`); інакше `color`. |
| `color2` | колір | Логотип: низ ромба. |
| `label_color` | колір | Підпис (і дата годинника). |
| `icon_color` | колір | Іконка (типово — як `color`). |
| `bg` | заливка | Тло модуля (вертикальний градієнт). |
| `hover` | колір | Тло під мишею (типово `hover` зі стилю). |
| `border` | колір | Лінії: бічні в заголовку, риска трею, роздільник, обведення логотипа. |
| `brackets`, `brackets_size` | колір, px | HUD-кутики навколо модуля / клітинки. |
| `inner` | колір | Логотип: внутрішній ромб. |
| `dot`, `dot_alpha` | колір, 0–1 | Воркспейси: крапка під непорожнім. |
| `meter_fill`, `meter_track` | заливка, колір | Шкала і її доріжка. |
| `meter_width`, `meter_height` | px | Розмір шкали (типово 26 × 3). |
| `font`, `label_font`, `icon_font` | `{ family, size, weight, italic }` | Шрифти; `family` — назва або токен теми `sans` / `mono` / `display` / `icons`. |
| `padding` | px або `[ліво, право]` | Внутрішні відступи. |
| `margin` | px або `[ліво, право]` | Відстань до сусідів. |
| `inset` | px | Відступ блоку від верху й низу панелі. |
| `offset_y` | px | Зсув тексту по вертикалі. |
| `min_width` | px | Найменша ширина (клітинки воркспейсів, spacer). |
| `max_width` | px | Найбільша ширина; у `title` значення ≤ 1 — частка ширини панелі. |
| `icon_size` | px | Розмір іконки; у `logo` — половина ромба. |
| `spacing` | px | Проміжок між клітинками воркспейсів / іконками трею. |
| `glow`, `glow_size` | колір, множник | М'яке світіння за модулем / клітинкою воркспейсу (типово розмір 1). |
| `state` | таблиця | Вигляд у станах: `[… .state.<стан>]`. |

Усі розміри — у px при масштабі 100% (множаться на масштаб монітора).

## Стиль панелі: `[style.bar]`

Секція `[bar]` теми; у `config.toml` перевизначається як `[style.bar]`.

| Ключ | Тип | Типово | Що робить |
|---|---|---|---|
| `position` | `"top"` / `"bottom"` | `"top"` | Край монітора. Знизу — не забудьте про док. |
| `height` | px | `30` | Висота панелі. |
| `margin` | 1, 2, 3 або 4 числа (як у CSS) | `[6, 8, 4, 8]` | Відступи панелі від країв смуги (верх, право, низ, ліво). Смуга = верх + висота + низ (типово 40). |
| `exclusive` | bool | `true` | Резервувати місце (AppBar), щоб вікна не залазили під бар. |
| `background` | заливка | `["bg2", "bg"]` | Тло панелі (вертикальний градієнт). |
| `border`, `border_width` | колір, px | `"line"`, `1` | Обведення; `0` — без нього. |
| `cut` | px | `9` | Зрізані кути (лівий верхній, правий нижній); `0` — прямі. |
| `radius` | px | `0` | Заокруглення; якщо > 0 — замість зрізів. |
| `accent` | заливка | `[[0, "accent3@0"], [0.35, "accent3"], [0.6, "accent2"], [0.85, "accent"], [1, "white"]]` | Світлова лінія вздовж краю. |
| `accent_height` | px | `1.5` | Товщина лінії; `0` — без неї. |
| `accent_start` | 0–1 | `0.45` | Звідки лінія починається (частка ширини). |
| `accent_alpha`, `accent_alpha_unfocused` | 0–1 | `0.9`, `0.35` | Яскравість на моніторі у фокусі / без фокусу. |
| `accent_edge` | `"bottom"` / `"top"` / `"none"` | `"bottom"` | Край, уздовж якого лінія. |
| `padding` | px або `[ліво, право]` | `[10, 12]` | Відступи всередині панелі. |
| `section_gap` | px | `8` | Проміжок після лівої групи. |
| `center_gap` | px | `10` | Найменша відстань від центру до бічних груп. |
| `title_space`, `title_space_narrow` | px | `220`, `12` | Скільки місця лишати заголовку, коли правій групі тісно (широкий / вузький монітор). |
| `wide` | px | `1400` | Від цієї ширини монітор «широкий». |
| `title_min` | px | `60` | Заголовок, вужчий за це, не показується. |
| `hover` | колір | `"accent@0.08"` | Типове тло модуля під мишею. |
| `module` | таблиця | — | Вигляд модулів за типом або назвою: `[style.bar.module.cpu]`. |
| `state` | таблиця | — | Спільний вигляд станів: `[style.bar.state.critical]`. |
| `wave`, `frame` | таблиця | — | Орнаменти: XMB-хвиля і рамка з ромбами, див. [theme.md](theme.md#орнаменти-wave-і-frame). |

Зміна `position`, `height`, `margin` чи `exclusive` перебудовує вікно бару на льоту.

## Приклади

### Мінімалістичний бар знизу

```toml
[bar]
left = ["workspaces"]
center = ["clock"]
right = ["tray", "volume", "kbd"]

[bar.module.workspaces]
show_empty = false
format = "{index}"

[bar.module.clock]
format = "%H:%M · %a %-d"
format_date = ""
fill = "ink"

[style.bar]
position = "bottom"
height = 26
margin = [0, 0, 0, 0]
cut = 0
border_width = 0
accent_edge = "top"
background = "bg@0.85"
```

### Заокруглена «пігулка» з роздільниками

```toml
[bar]
right = ["cpu", "separator", "mem", "separator", "disk", "spacer", "clock"]

[bar.module.disk]
path = "D:\\"
format = "{free_pct}% вільно"
on_click = "exec explorer.exe D:\\"

[style.bar]
radius = 10
margin = [6, 120, 4, 120]
background = "bg@0.75"
border = "accent@0.35"
accent_height = 0
```

### Медіа і GPU

```toml
[bar]
center = ["media"]
right = ["gpu", "tray", "cpu", "mem", "net", "volume", "kbd", "clock"]

[bar.module.media]
format = "{artist:.20} — {title:.30}"
hide_paused = true

[bar.module.gpu]
format = "{util}% {temp}°"
tooltip = "{name}: {mem_used} / {mem_total}"
states = { warning = 70, critical = 95 }
```

Тут заголовок вікна не показується (у центрі — медіа), тож і підказки модулів не видно.

### Різні бари на моніторах

```toml
[bar]
monitors = "all"

[bar.monitor.primary]
right = ["tray", "cpu", "mem", "net", "volume", "kbd", "clock"]

[bar.monitor.secondary]
left = ["workspaces"]
center = ["title"]
right = ["clock"]
```

### Свої іконки воркспейсів

```toml
[bar.module.workspaces]
format = ""                 # лише іконки
icons = { "1" = "globe", "2" = "code", "3" = "music", "4" = "chat", "5" = "icons\\ws5.png" }
icon_size = 15
[bar.module.workspaces.state.empty]
icon_color = "ink_faint"
```
