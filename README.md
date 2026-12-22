<div align="center">

<img src="assets/io.github.wioletowa.rune.svg" width="128" alt="Иконка RUNE">

# RUNE

Лёгкий медиаплеер для Wayland на Rust.

<img src="docs/play.png" width="720" alt="Воспроизведение видео в RUNE">

</div>

## Возможности

- Видео и аудио, встроенные обложки, очередь файлов
- Выбор звуковой дорожки и субтитров, скорость от 0,5× до 2×
- Перетаскивание файлов и целых папок в окно
- MPRIS: управление через `playerctl` и виджеты рабочего стола
- Цвета из палитры `hikari-colors.css`, меняются на лету

| Стартовый экран | Выбор скорости |
|:---:|:---:|
| <img src="docs/home.png" alt="Стартовый экран"> | <img src="docs/menu.png" alt="Меню скорости"> |

## Сборка

Arch Linux:

```sh
sudo pacman -S --needed rust pkgconf wayland sdl3 dav1d gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad gst-plugins-ugly gst-libav ttf-dejavu
git clone https://github.com/wioletowa/rune
cd rune
cargo build --release --locked
./target/release/rune видео.mkv
```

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
