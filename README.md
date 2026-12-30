<div align="center">

<img src="assets/io.github.wioletowa.rune.svg" width="128" alt="Иконка RUNE">

# RUNE

Лёгкий медиаплеер и просмотрщик изображений на Rust.

<img src="docs/play.png" width="720" alt="Воспроизведение видео в RUNE">

</div>

## Возможности

- [Текст, код, HTML, PDF, содержимое архивов и папок](docs/guide.md#документы-и-папки)
- Изображения с масштабированием и панелью сведений по клавише I
- Видео и аудио, встроенные обложки, очередь файлов
- Выбор звуковой дорожки и субтитров, скорость от 0,5× до 2×
- Перетаскивание файлов и целых папок в окно
- MPRIS: управление через `playerctl` и виджеты рабочего стола

| Стартовый экран | Выбор скорости |
|:---:|:---:|
| <img src="docs/home.png" alt="Стартовый экран"> | <img src="docs/menu.png" alt="Меню скорости"> |

## NixOS

При включённых `nix-command` и `flakes` запустить без установки или установить в профиль можно так

```sh
nix run github:wioletowa/rune
nix profile install github:wioletowa/rune
```

Пакет уже включает предпросмотр по пробелу в Nautilus. Если установлен Sushi, уберите его из конфигурации во избежание конфликта. В локальном клоне используйте `nix run .` или `nix build .`. Поддерживаются `x86_64-linux` и `aarch64-linux`. [Установка через конфигурацию NixOS и подключение Nautilus](docs/guide.md#nixos).

## Сборка на Arch Linux

```sh
sudo pacman -S --needed rust pkgconf wayland sdl3 dav1d gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad gst-plugins-ugly gst-libav ttf-dejavu poppler libarchive coreutils
git clone https://github.com/wioletowa/rune
cd rune
cargo build --release --locked
./target/release/rune видео.mkv
```

## Предпросмотр в Nautilus

Для локальных файлов и папок RUNE можно назначить обработчиком пробела вместо Sushi. При установке через Nix сервис уже включён. Для ручной сборки в корне проекта выполните `./preview.sh enable`. Для возврата к системному обработчику выполните `./preview.sh disable`. [Устройство и ограничения режима](docs/guide.md#предпросмотр-в-nautilus).

## Клавиши

| Клавиша | Действие |
|---|---|
| `O` | Открыть файлы |
| `Пробел` | Пауза |
| `←` `→` | Перемотка на 5 секунд |
| `↑` `↓` | Громкость, с `Shift` по 1% |
| `M` | Без звука |
| `P` `N` | Предыдущий и следующий файл |
| `F` | Полный экран |
| `R` | Скорость |
| `C` | Звук и субтитры |
| `L` | Очередь |
| `Q` | Выход |

Установка иконки, MPRIS, настройка цветов и тесты описаны в [подробном руководстве](docs/guide.md).
