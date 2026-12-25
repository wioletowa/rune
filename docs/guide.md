# RUNE: подробности

Оконный плеер на Rust под Wayland. SDL3 рисует видео и интерфейс, GStreamer синхронизирует звук с видео. Для AV1 встроен адаптер к системной библиотеке dav1d. GTK и mpv не требуются.

## Сборка

Нужны Rust с Cargo, pkg-config, SDL3, GStreamer с базовыми библиотеками и dav1d. Для текста используется установленный моноширинный шрифт. Путь к своему TTF можно указать в RUNE_FONT.

Пакеты для Arch Linux и сборка из корня проекта

```sh
sudo pacman -S --needed rust pkgconf wayland sdl3 dav1d gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad gst-plugins-ugly gst-libav ttf-dejavu
cargo build --release --locked
./target/release/rune
```

Установка иконки и пункта меню для текущего пользователя, команды выполняются из корня проекта

```sh
install -Dm644 assets/io.github.wioletowa.rune.svg ~/.local/share/icons/hicolor/scalable/apps/io.github.wioletowa.rune.svg
install -d ~/.local/share/applications
sed "s|^Exec=rune|Exec=\"$PWD/target/release/rune\"|" assets/io.github.wioletowa.rune.desktop > ~/.local/share/applications/io.github.wioletowa.rune.desktop
```

Можно передать файлы при запуске или перетащить их в окно. Каждый новый набор заменяет очередь. Поддержка контейнеров и кодеков зависит от установленных плагинов GStreamer. Для системного диалога в Wayland нужен работающий файловый портал рабочего стола.

```sh
./target/release/rune "первый ролик.mp4" второй.mkv
```

| Клавиши | Действие |
|---|---|
| O или [+] | Открыть файлы |
| Пробел или клик по видео | Пауза, продолжить, повторить после конца |
| ← / → | Перемотать на 5 секунд, нажатия подряд складываются на экране: +5, +10, +15 |
| Клик или перетаскивание по шкале | Перейти к выбранному времени |
| ↑ / ↓ или колёсико | Громкость по 5%, с Shift по 1% |
| M | Выключить или вернуть звук |
| P / N | Предыдущий или следующий файл |
| F, F11 или двойной клик по видео | Полный экран |
| R или [1.0x] | Скорость от 0,5× до 2× с шагом 0,25 |
| C или [CC] | Выбор звука и встроенных субтитров, отключение субтитров |
| L или [2/12] | Список очереди, клик по строке запускает файл |
| Esc | Закрыть меню или выйти из полного экрана |
| Q | Закрыть |

В полном экране подведи курсор к нижнему краю, чтобы показать панель поверх видео. При перетаскивании ползунка панель остаётся видимой. Для аудио RUNE показывает встроенную обложку, если она есть в тегах файла.

Курсор в полном экране скрывается через две секунды без движения, если он вне панели и меню закрыто. Длинные списки дорожек прокручиваются колёсиком. При перетаскивании файла в окно появится стрелка. Отпусти файл для запуска или уведи его за пределы окна для отмены.

Папку можно перетащить в окно или передать при запуске. В очередь попадут видео и аудио из неё и вложенных папок, по порядку имён: `2.mkv` раньше `10.mkv`. Скрытые файлы и ссылки на папки пропускаются. Если открыть сразу несколько файлов, останутся только видео и аудио. Файл, который не удалось открыть, пропускается, причина выводится в терминал.

## MPRIS

RUNE регистрирует каждое окно на сеансовой шине D-Bus под именем `org.mpris.MediaPlayer2.rune.instance<PID>`. Hikari и другие клиенты MPRIS получают статус, название, исполнителя, альбом, длительность и позицию. Встроенная обложка для виджета сохраняется во временный файл на время воспроизведения трека. Без D-Bus локальное управление остаётся доступным.

```sh
playerctl -p rune play-pause
playerctl -p rune next
playerctl -p rune position 5+
```

В фокусе плеер принимает медиаклавиши через SDL. Глобальные клавиши зависят от привязок рабочего окружения к MPRIS.

Во Flatpak имя другое, поэтому вместо `-p rune` нужно `-p io.github.wioletowa.rune`.

## Flatpak

Нужны flatpak-builder, `org.freedesktop.Sdk//25.08` и `org.freedesktop.Sdk.Extension.rust-stable//25.08` из Flathub. Команда выполняется из корня проекта.

```sh
flatpak-builder --user --install --force-clean target/flatpak flatpak/io.github.wioletowa.rune.yml
flatpak run io.github.wioletowa.rune
```

После изменения зависимостей обнови список крейтов: `python3 flatpak/cargo-sources.py`.

Плееру доступны на чтение папки «Видео», «Музыка» и «Загрузки». Файлы из других мест открываются через диалог, файловый менеджер или перетаскивание, если программа-источник поддерживает портал.

## Проверка

```sh
cargo test --release
# Для короткого тестового видео длительностью 2–10 секунд
SDL_VIDEO_DRIVER=dummy RUNE_TEST_VIDEO=clip.mp4 cargo test --release playback -- --ignored
RUNE_TEST_MKV=multi.mkv cargo test --release switch_tracks -- --ignored
RUNE_TEST_ROTATED=phone.mp4 cargo test --release rotated_subtitles -- --ignored
RUNE_TEST_OGV=clip.ogv cargo test --release ogg_title -- --ignored
RUNE_TEST_AUDIO=track.mp3 RUNE_EXPECT_COVER=1 cargo test --release audio_cover -- --ignored
```

## Цвета

RUNE читает `$XDG_CONFIG_HOME/gtk-4.0/hikari-colors.css` (обычно `~/.config/gtk-4.0/hikari-colors.css`) напрямую, без GTK. Раз в секунду проверяет время изменения файла. Для другого файла задай `RUNE_COLORS=/путь/к/палитре.css`. Поддерживаются строки `@define-color имя #RRGGBB;` для `view_bg_color`, `window_bg_color`, `window_fg_color`, `accent_color`, `accent_bg_color` и `borders`. При отсутствии файла используется встроенная палитра.
