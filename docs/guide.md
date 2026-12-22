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
install -Dm644 assets/rune.svg ~/.local/share/icons/hicolor/scalable/apps/rune.svg
install -d ~/.local/share/applications
sed "s|^Exec=rune|Exec=\"$PWD/target/release/rune\"|" assets/rune.desktop > ~/.local/share/applications/rune.desktop
```

Можно передать файлы при запуске или перетащить их в окно. Каждый новый набор заменяет очередь. Поддержка контейнеров и кодеков зависит от установленных плагинов GStreamer. Для системного диалога в Wayland нужен работающий файловый портал рабочего стола.

```sh
./target/release/rune "первый ролик.mp4" второй.mkv
```

| Клавиши | Действие |
|---|---|
| O или [+] | Открыть файлы |
| Пробел или клик по видео | Пауза, продолжить, повторить после конца |
| ← / → | Перемотать на 5 секунд |
| Клик или перетаскивание по шкале | Перейти к выбранному времени |
| ↑ / ↓ или колёсико | Громкость |
| M | Выключить или вернуть звук |
| P / N | Предыдущий или следующий файл |
| F, F11 или двойной клик по видео | Полный экран |
| R или [1.0x] | Скорость от 0,5× до 2× с шагом 0,25 |
| C или [CC] | Выбор звука и встроенных субтитров, отключение субтитров |
| Esc | Закрыть меню или выйти из полного экрана |
| Q | Закрыть |

В полном экране подведи курсор к нижнему краю, чтобы показать панель поверх видео. При перетаскивании ползунка панель остаётся видимой. Для аудио RUNE показывает встроенную обложку, если она есть в тегах файла.

Курсор в полном экране скрывается через две секунды без движения, если он вне панели и меню закрыто. Длинные списки дорожек прокручиваются колёсиком. При перетаскивании файла в окно появится стрелка. Отпусти файл для запуска или уведи его за пределы окна для отмены.

## MPRIS

RUNE регистрирует каждое окно на сеансовой шине D-Bus под именем `org.mpris.MediaPlayer2.rune.instance<PID>`. Hikari и другие клиенты MPRIS получают статус, название, исполнителя, альбом, длительность и позицию. Встроенная обложка для виджета сохраняется во временный файл на время воспроизведения трека. Без D-Bus локальное управление остаётся доступным.

```sh
playerctl -p rune play-pause
playerctl -p rune next
playerctl -p rune position 5+
```

В фокусе плеер принимает медиаклавиши через SDL. Глобальные клавиши зависят от привязок рабочего окружения к MPRIS.

## Проверка

```sh
cargo test --release
# Для короткого тестового видео длительностью 2–10 секунд
SDL_VIDEO_DRIVER=dummy RUNE_TEST_VIDEO=clip.mp4 cargo test --release playback -- --ignored
RUNE_TEST_MKV=multi.mkv cargo test --release switch_tracks -- --ignored
RUNE_TEST_AUDIO=track.mp3 RUNE_EXPECT_COVER=1 cargo test --release audio_cover -- --ignored
```

## Цвета

RUNE читает `$XDG_CONFIG_HOME/gtk-4.0/hikari-colors.css` (обычно `~/.config/gtk-4.0/hikari-colors.css`) напрямую, без GTK. Раз в секунду проверяет время изменения файла. Для другого файла задай `RUNE_COLORS=/путь/к/палитре.css`. Поддерживаются строки `@define-color имя #RRGGBB;` для `view_bg_color`, `window_bg_color`, `window_fg_color`, `accent_color`, `accent_bg_color` и `borders`. При отсутствии файла используется встроенная палитра.
