# Вікна: правила, оформлення, рамка, анімації, розкладки, відступи

Усе описане тут — у `%APPDATA%\tessel\config.toml`. Перечитати конфіг: **Alt+Shift+R**
(або команда `reload`). Кожна секція необов'язкова: якщо ключа немає, Tessel поводиться
як раніше. Зламана секція `[decor]` не ламає решту конфігу — у лозі з'явиться попередження,
а оформлення лишиться як було.

Розміри в пікселях задаються **при масштабі 100%** і множаться на масштаб монітора
(як `[gaps]` і `[reserve]`).

Кольори можна задавати так:

| Запис | Що означає |
|---|---|
| `"accent"` | токен теми (`bg`, `bg2`, `line`, `line2`, `ink`, `ink_dim`, `ink_faint`, `accent`, `accent2`, `accent3`, `warn`, `crit`, `white`, `black`, `panel_top`, `panel_bottom`) |
| `"accent@0.5"` | токен із прозорістю (для рамки-оверлею; DWM прозорість ігнорує) |
| `"#7fe9ff"`, `"#7fe9ff80"` | значення |
| `"default"` | системний колір Windows (лише для кольорів DWM) |
| `"none"` | без кольору; для рамки DWM — рамки немає |

---

## 1. Правила вікон `[[rules]]`

Правило перевіряється, коли Tessel бере вікно під керування. Спрацьовує **перше** правило,
у якого збіглися всі задані `match_*`.

### Умови

| Ключ | Що порівнюється |
|---|---|
| `match_exe` | ім'я exe процесу (`firefox.exe`) |
| `match_class` | клас вікна (`MozillaWindowClass`; подивитися — `list.cmd`) |
| `match_title` | заголовок вікна |

Значення — **підрядок без урахування регістру** (старий синтаксис, працює як раніше) або
**регулярний вираз** із префіксом `re:`:

```toml
match_title = "re:^Picture-in-Picture$"   # точний збіг
match_exe = "re:(?i)^(mpv|vlc)\\.exe$"     # (?i) — без урахування регістру
match_title = 're:\d+ нових повідомлень'   # у '…' (літеральний рядок TOML) не треба подвоювати \
```

Регулярні вирази — синтаксис Rust `regex` (як PCRE без зворотних посилань). Регістр
**враховується**, якщо не написати `(?i)`. Поганий вираз — попередження в лозі, поле нічого не збігає.

### Дії

| Ключ | Тип | Що робить |
|---|---|---|
| `action` | `"tile"` \| `"float"` \| `"ignore"` | тайлити, зробити плаваючим, не чіпати взагалі |
| `workspace` | 1…9 | відкривати на цьому воркспейсі |
| `monitor` | `"primary"`, `"2"`, `"DISPLAY2"` | відкривати на воркспейсі, який зараз показано на цьому моніторі (якщо немає `workspace`) |
| `size` | `"800x600"`, `"60%x70%"` | розмір плаваючого вікна (px при 100% або відсоток робочої області монітора) |
| `position` | `"center"`, `"40,40"`, `"10%,5%"` | позиція плаваючого вікна відносно лівого верхнього кута робочої області (з відступами) |
| `opacity_active` | 0.3…1.0 | непрозорість вікна у фокусі |
| `opacity_inactive` | 0.3…1.0 | непрозорість без фокусу (замість `[effects] inactive_opacity`) |
| `no_opacity` | bool | завжди непрозоре (як `[effects] opacity_ignore`) |
| `no_anim` | bool | без анімацій (переміщення, появи, перемикання воркспейсу) |
| `no_border` | bool | без рамки: колір DWM не чіпаємо, оверлей не малюємо |
| `fullscreen` | bool | одразу на весь монітор (як Alt+F) |
| `decor` | таблиця | оформлення DWM лише цього вікна (див. розділ 2) |

`size`/`position` діють лише на **плаваючі** вікна і лише при відкритті. Розмір без позиції —
вікно по центру; позиція без розміру — розмір лишається як є. `size`, `position`, `fullscreen`
і анімація появи застосовуються до нових вікон, а не до тих, що вже були відкриті до запуску Tessel.

Після `reload` правила заново зіставляються з уже відкритими вікнами: змінюються прозорість,
рамка й оформлення, але не воркспейс і не плаваючий / тайловий стан.

### Приклади

```toml
# Картинка в картинці — плаваюча, 480×270 у правому нижньому куті, завжди непрозора
[[rules]]
match_title = "re:^Picture-in-Picture$"
action = "float"
size = "480x270"
position = "75%,75%"
no_opacity = true

# Відеоплеєри: без прозорості, анімацій, з прямими кутами
[[rules]]
match_exe = "re:(?i)^(mpv|vlc)\\.exe$"
no_opacity = true
no_anim = true
decor = { corners = "square" }

# Telegram — завжди на 3-му воркспейсі, трохи прозорий без фокусу
[[rules]]
match_exe = "Telegram.exe"
workspace = 3
opacity_inactive = 0.8

# Калькулятор — плаваючий по центру другого монітора
[[rules]]
match_exe = "CalculatorApp.exe"
action = "float"
monitor = "2"
position = "center"

# Гра у вікні — одразу на весь екран, без рамки
[[rules]]
match_class = "UnityWndClass"
fullscreen = true
no_border = true
```

---

## 2. Оформлення DWM `[decor]`

Атрибути DWM Windows 11, які Tessel ставить **керованим** вікнам. Не задане — не чіпаємо.
При виході Tessel повертає все як було; після аварії це робить охоронець (`tessel-guard.exe`) —
оригінали записуються в журнал `%LOCALAPPDATA%\tessel\journal.json` **до** зміни.

| Ключ | Значення | Атрибут DWM |
|---|---|---|
| `corners` | `"default"` \| `"round"` \| `"round_small"` \| `"square"` | DWMWA_WINDOW_CORNER_PREFERENCE |
| `dark_title` | bool | DWMWA_USE_IMMERSIVE_DARK_MODE |
| `caption_color` | колір | DWMWA_CAPTION_COLOR (фон заголовка) |
| `text_color` | колір | DWMWA_TEXT_COLOR (текст заголовка) |
| `active_border` | колір | DWMWA_BORDER_COLOR вікна у фокусі (замість `[border] color`) |
| `inactive_border` | колір | DWMWA_BORDER_COLOR вікон без фокусу |
| `backdrop` | `"auto"` \| `"none"` \| `"mica"` \| `"acrylic"` \| `"tabbed"` | DWMWA_SYSTEMBACKDROP_TYPE (Windows 11 22H2+) |

Зауваги:

- Кольори заголовка діють лише на вікна зі **стандартним** заголовком. Браузери, VS Code,
  Telegram малюють заголовок самі — для них це не змінить нічого (рамка й кути — змінять).
- Фон Mica/Acrylic видно лише там, де застосунок лишає фон прозорим (звичайно — заголовок
  і програми WinUI). Для класичних Win32 вікон зміниться хіба заголовок.
- `[border]` працює як раніше: `enabled = false` вимикає рамку вікна у фокусі (і оверлей),
  `color` — її колір, якщо не задано `active_border`.

Значення можна задати і в темі: секція `[decor]` файлу теми (або `[style.decor]` у конфігу).
Значення з `[decor]` конфігу мають пріоритет.

Перевизначення для окремих вікон — у правилі:

```toml
[[rules]]
match_exe = "WindowsTerminal.exe"
decor = { backdrop = "acrylic", corners = "round_small", inactive_border = "none" }
```

### Приклад

```toml
[decor]
corners = "round"
dark_title = true
caption_color = "bg2"
text_color = "ink"
active_border = "accent"
inactive_border = "line2"
backdrop = "mica"
```

---

## 3. Власна рамка `[decor.border]`

| Ключ | Типово | Що робить |
|---|---|---|
| `mode` | як у темі, інакше `"dwm"` | `"dwm"` — колір системної рамки; `"overlay"` — власна рамка |
| `width` | `2` | товщина, px при 100% |
| `radius` | `8` | радіус кутів (внутрішній край; у Windows 11 вікна заокруглені на 8) |
| `active` | `["accent", "accent3"]` | заливка: колір, рівномірний градієнт `["a", "b", …]`, з позиціями `[[0.0, "a"], [1.0, "b"]]` або іменований градієнт теми `"grad:accent"` |
| `inactive` | — | колір **рамки DWM** вікон без фокусу (оверлей малюється лише навколо вікна у фокусі) |
| `angle` | `45` | напрям градієнта, градуси (0 — зліва направо, 90 — згори вниз) |
| `rotate` | `false` | повільно обертати градієнт |
| `rotate_period` | `6` | секунд на повний оберт |

Рамка-оверлей — окреме прозоре вікно ядра одразу над вікном у фокусі: пропускає мишу,
ніколи не бере фокус, не видно в Alt+Tab. Іде за вікном під час анімацій і перетягування.
Ховається, коли вікно згорнуте, на весь екран (Alt+F або гра), у режимі гри і на паузі.
У режимі `"overlay"` колір системної рамки вікна у фокусі не змінюється.

Значення можна задати і в темі (секція `[border]` теми / `[style.border]`); конфіг має пріоритет.
Колір рамки з правила (`decor = { active_border = "warn" }`) замінює заливку для цього вікна.

```toml
[decor.border]
mode = "overlay"
width = 2
radius = 8
active = [[0.0, "accent3"], [0.5, "accent2"], [1.0, "accent"]]
inactive = "line"
rotate = true
rotate_period = 8
```

Обертання перемальовує рамку ~30 разів на секунду — це трохи процесора. Без обертання
рамка малюється лише коли вікно змінює розмір.

---

## 4. Анімації `[decor.animations]`

### Криві

```toml
[decor.animations]
curves = { smooth = [0.05, 0.9, 0.1, 1.05], snappy = [0.2, 0.9, 0.1, 1.0] }
```

Крива — cubic-bezier `[x1, y1, x2, y2]` (як `bezier` у Hyprland чи `cubic-bezier()` у CSS).
`x1`, `x2` — у межах 0…1; `y` може виходити за 1 — тоді вікно трохи «перелітає» ціль і повертається.

Вбудовані назви: `default` (стара крива Tessel — швидкий старт, м'яка посадка), `linear`,
`ease`, `ease-in`, `ease-out`, `ease-in-out`.

### Події

| Ключ | Поля | Типово |
|---|---|---|
| `move` | `curve`, `ms` | крива `default`, `ms` = `[effects] animation_ms` (180) |
| `open` | `style` = `"none"` \| `"fade"` \| `"pop"`, `ms`, `curve`, `scale` | `"none"`, 160 мс, `scale = 0.85` |
| `workspace` | `style` = `"none"` \| `"fade"` \| `"slide"` \| `"slidevert"`, `ms`, `curve`, `distance` | `"none"`, 220 мс, `distance = 0.2` |

- `move` — переміщення тайлів (розкладка змінилась, Alt+V, переміщення, ресайз).
  `[effects] animation_ms` лишається скороченням: `move.ms`, якщо задано, має пріоритет;
  `0` — без анімації.
- `open` — поява нового вікна. `"fade"` — проявляється з прозорого (тайлове при цьому ще й
  пливе на своє місце, як раніше); `"pop"` — виростає з `scale` розміру і проявляється.
  Вікно з'являється на екрані трохи раніше, ніж Tessel про нього дізнається, тож на мить
  може блимнути.
- `workspace` — перемикання воркспейсу на моніторі. `"fade"` — вікна нового воркспейсу
  проявляються; `"slide"` — заїжджають збоку (з правого, якщо номер воркспейсу більший,
  з лівого — якщо менший) на `distance` ширини монітора і проявляються; `"slidevert"` — те
  саме згори / знизу. Анімація закінчується рівно там, де вікна стали б без неї.
  Вікна, що вже прозорі самі по собі, не анімуються.

Анімації вимикаються для вікон із правилом `no_anim` і в режимі гри.

```toml
[decor.animations]
curves = { smooth = [0.05, 0.9, 0.1, 1.05] }
move = { curve = "smooth", ms = 220 }
open = { style = "pop", ms = 180, curve = "ease-out" }
workspace = { style = "slide", ms = 250, curve = "smooth", distance = 0.15 }
```

---

## 5. Відступи `[gaps]`

| Ключ | Типово | Що робить |
|---|---|---|
| `inner` | 8 | між вікнами |
| `outer` | 8 | від країв робочої області |
| `smart_gaps` | `false` | одне тайлове вікно на воркспейсі — без відступів |
| `[gaps.workspace.N]` | — | `inner` / `outer` для воркспейсу N (1…9) |
| `[gaps.monitor."<монітор>"]` | — | `inner` / `outer` для монітора: `"primary"`, номер `"2"` або частина імені `"DISPLAY2"` |

Пріоритет: воркспейс > монітор > загальні. Не задане в перевизначенні береться з рівня нижче.

```toml
[gaps]
inner = 8
outer = 8
smart_gaps = true

[gaps.workspace.5]      # «кінотеатр»: без відступів
inner = 0
outer = 0

[gaps.monitor.primary]
outer = 16
```

---

## 6. Розкладки `[layout]`

| Ключ | Типово | Що робить |
|---|---|---|
| `default` | `"dwindle"` | розкладка воркспейсів: `"dwindle"` \| `"master"` |
| `[layout.workspace]` | — | розкладка окремих воркспейсів: `"2" = "master"` |
| `split_ratio` | 0.5 | dwindle: частка першого вікна в новому поділі |
| `resize_step` | 0.05 | крок ресайзу (і для master) |
| `master_ratio` | 0.55 | master: частка головного вікна |
| `master_count` | 1 | master: скільки головних вікон |
| `master_side` | `"left"` | master: де головні — `"left"` \| `"right"` \| `"top"` \| `"bottom"` |

**dwindle** — дерево, як у Hyprland: нове вікно ділить вікно у фокусі по довшій стороні.

**master** — головні вікна займають `master_ratio` області з боку `master_side`, решта —
стосом поруч, порівну. Порядок вікон — той самий, що й у дереві: переміщення (Alt+Shift+H/J/K/L)
міняє вікна місцями, зокрема з головним. Ресайз (Alt+Ctrl+H/L для лівого / правого боку,
Alt+Ctrl+J/K для верхнього / нижнього) змінює частку головного: вікно у фокусі ширшає.
Дерево dwindle при цьому зберігається — повернення до dwindle повертає попередню розкладку.

### Команди

| Команда | Що робить |
|---|---|
| `layout dwindle` / `layout master` | розкладка воркспейсу вікна у фокусі |
| `layout toggle` (або `layout`) | перемкнути dwindle ↔ master |
| `master-ratio +0.05` / `master-ratio -0.05` | змінити частку головного |
| `master-ratio 0.6` | задати частку (0.1…0.9) |
| `master-count +1` / `master-count -1` / `master-count 2` | кількість головних (1…9) |

Вибране командами живе до перезапуску Tessel (і переживає `reload`).

```toml
[layout]
default = "dwindle"
master_ratio = 0.6
master_side = "left"

[layout.workspace]
"2" = "master"
"3" = "master"

[keys]
"alt+m" = "layout toggle"
"alt+ctrl+m" = "master-count +1"
"alt+ctrl+shift+m" = "master-count -1"
"alt+ctrl+u" = "master-ratio -0.05"
"alt+ctrl+i" = "master-ratio +0.05"
```

---

## 7. Повний приклад

```toml
[gaps]
inner = 10
outer = 12
smart_gaps = true

[layout]
default = "dwindle"
[layout.workspace]
"2" = "master"

[border]
enabled = true
color = "#7fe9ff"

[decor]
corners = "round"
dark_title = true
inactive_border = "line"

[decor.border]
mode = "overlay"
width = 2
active = ["accent3", "accent"]
rotate = true

[decor.animations]
curves = { smooth = [0.05, 0.9, 0.1, 1.05] }
move = { curve = "smooth" }
open = { style = "pop" }
workspace = { style = "slide", curve = "smooth" }

[[rules]]
match_title = "re:^Picture-in-Picture$"
action = "float"
size = "480x270"
position = "75%,75%"
no_opacity = true
```

## Що відновлюється після виходу / аварії

| Що змінюємо | Повертаємо |
|---|---|
| прозорість вікон (`[effects]`, правила, анімації проявлення) | як була (`journal.faded`) |
| кути, темний заголовок, кольори заголовка, фон | значення до Tessel, кольори — системні (`journal.decor`) |
| колір рамки DWM | системний |
| рамка-оверлей | вікно ядра, зникає разом із ним |
