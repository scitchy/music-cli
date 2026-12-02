# music-cli

> **Форк `scitchy/music-cli`.** В эту версию добавлены **Яндекс Музыка** (поиск, вход в аккаунт, «Моя волна», плейлисты и лайки) и **SoundCloud** (поиск, воспроизведение и скачивание через `yt-dlp`). Пока что проверено только на **Windows 10 и 11**, другие системы не проверял.

Быстрый портативный Hi-Res аудиоплеер для терминала (Windows и Linux) на Rust (`ratatui` + `symphonia` + `cpal` / `wasapi` + `rustfft`).

![music-cli demo](assets/demo.gif)

## Установка одной командой

> Сборка этого форка с Яндекс Музыкой доступна только для **Windows 10/11**. Инструкции для Linux/Arch ниже относятся к оригинальному проекту.

### Linux (x86_64)

```sh
curl -fsSL https://raw.githubusercontent.com/noobsera13-hash/music-cli/main/install.sh | sh
```

### Arch Linux (x86_64, pacman) (починил многое https://github.com/Namilsk)

Скачай пакет `music-cli-0.3.0-1-x86_64.pkg.tar.zst` и установи его через `pacman`. [Пакет из релиза v0.3.0](https://github.com/noobsera13-hash/music-cli/releases/download/v0.3.0/music-cli-0.3.0-1-x86_64.pkg.tar.zst)

```sh
sudo pacman -U ./music-cli-0.3.0-1-x86_64.pkg.tar.zst
```

### Windows 10/11 (PowerShell) — сборка форка

```powershell
irm https://raw.githubusercontent.com/scitchy/music-cli/yandex-music/install.ps1 | iex
```

### Windows 10/11 (CMD / Командная строка)

```cmd
powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://raw.githubusercontent.com/scitchy/music-cli/yandex-music/install.ps1 | iex"
```

После установки открывай любой терминал и пиши:

```sh
music
```

- Если открыть терминал прямо внутри папки с музыкой и написать `music`, плеер сразу откроет треки из этой папки.
- Можно передать папку явно: `music ~/Music` (Linux) или `music "D:\Music"` (Windows).
- `F1` «все треки» показывает музыку из всех папок библиотеки без дублей. Из копий выбирается та, что ближе к корню библиотеки.
- `F4` «плейлисты» открывает папки со всеми их треками. Раскладывай музыку по папкам в файловом менеджере.
- `F5` или «Играть папку» запускает открытую папку вместе с подпапками. `Backspace`, `..` и клик по пути ведут назад. Файлы `.m3u` и `.m3u8` открываются в режиме чтения.

### Сборка из исходников на Linux

Нужны `rust` (`cargo`), `pkg-config` и заголовочные файлы ALSA:
- Debian / Ubuntu: `sudo apt install libasound2-dev pkg-config`
- Fedora: `sudo dnf install alsa-lib-devel pkgconf-pkg-config`
- Arch: `sudo pacman -S alsa-lib pkgconf`

```sh
cargo build --release --locked
cp target/release/term-player ~/.local/bin/music
```

## Возможности

- **Hi-Res локальный звук из коробки (один бинарник):** FLAC, WAV, ALAC, MP3, OGG, Opus, AAC/M4A, sinc-ресемплинг (`rubato`), на Linux вывод через ALSA / PipeWire / PulseAudio (F32/F64/I32/I16/U16), на Windows — WASAPI Shared + событийный **WASAPI Exclusive** с выбором ЦАП (`O`).
- **Обложки и визуализация:** `ASCII` (цветные символы), `Pixel` (`▀`) и `HD` (графика Kitty, Sixel или iTerm2 с переходом на Pixel, если терминал её не поддерживает). Режимы `диск` / `3d ось` / `статика` (`V`), анимация сборки частицами, FFT-визуализатор (Вокруг обложки → Столбики → Выкл, клавиша `E`). В режимах «статика» и «3d ось» спектр обрамляет обложку сплошными полосами с градиентом.
- **Вид плеера (`Tab` / `F`):** Split → Обложка + караоке → Обложка | текст → Чистая обложка → Split. Караоке поддерживает подсветку активного слова (`.lrc`, встроенные теги, автопоиск `lrclib.net` + кэш).
- **Стриминг:**
  - **YouTube Music (`2`):** полноэкранный каталог с обложками, поиск треков и альбомов, кнопка **«Моя волна»** с автопродолжением, быстрый запуск, стрим с перемоткой (HTTP Range + LRU), скачивание трека (`D`), автоустановка `yt-dlp` одной кнопкой (`I`), вход в аккаунт через Настройки (`O` — импорт cookies из браузера / `cookies.txt` или OAuth по коду) и управление коллекциями (`F5`).
  - **Интернет-радио (`3`):** 21 кураторская станция (включая Radio Paradise FLAC, SomaFM, Nightride FM, Radio Record) + поиск по `radio-browser.info`, ICY-метаданные, избранное (`B`).
  - **Яндекс Музыка (`4`):** поиск по каталогу и стрим с перемоткой (HTTP Range), вход в аккаунт по коду (`L`, OAuth Device Flow) — без входа доступен 30-секундный фрагмент, с входом полный трек. Пока только Windows 10/11.
  - **SoundCloud (`5`):** поиск, воспроизведение с перемоткой и скачивание трека (`D`). Работает через встроенный `yt-dlp` без входа в аккаунт. Так как SoundCloud может быть недоступен напрямую, для него можно задать отдельный HTTP/SOCKS5-прокси: `O` → раздел **SoundCloud** (`P`). Остальные источники через этот прокси не идут. SoundCloud отдаёт HLS, поэтому трек сначала скачивается в `%LOCALAPPDATA%\music-cli\sc-cache` и затем играется из файла; повторно берётся из кэша. DRM-треки не поддерживаются — вместо них будет понятная ошибка.

## Основные клавиши

| Клавиша | Действие |
|---|---|
| `Space` | Пауза / Пуск |
| `←` / `→` | Перемотка −10с / +10с |
| `N` / `P` | Следующий / Предыдущий трек |
| `Tab` / `F` | Сменить вид плеера · `Esc` возвращает в Split |
| `V` / `G` / `E` | Режим обложки / ASCII → Pixel → HD / визуализатор |
| `H` / `Р` | Показать или скрыть руки в Zen с обложкой по центру |
| `1` / `2` / `3` / `4` / `5` | Локальные / YouTube Music / Радио / Яндекс Музыка / SoundCloud |
| `/` | Поиск · `S` / `Shift+S` — сортировка · `Z` / `R` — `⇄` / `↻` |
| `O` | Настройки (смена папки `C`, выбор ЦАП, WASAPI Shared/Exclusive `M`, прокси SoundCloud `P`) |
| `?` / `Q` | Справка / Выход |
