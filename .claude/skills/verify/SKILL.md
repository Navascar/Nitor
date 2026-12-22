---
name: verify
description: Перевірити зміну в Nitor, справді запустивши програму чи інсталятор під Linux без екрана — збірка, знімки вікон, пошкоджені дані. Використовуй після змін у вигляді, запуску, налаштуваннях чи інсталяторі.
---

# Перевірка Nitor запуском

Програма вміє сама зберегти знімок свого вікна й закритися. Мета — побачити змінену частину на знімку, а не лише
зелені тести. Знімки й налаштування тримайте в тимчасовій теці, не в репозиторії.

## Системні пакети (чиста хмарна сесія)

Без `libxkbcommon-x11-0` програма падає ще до вікна, без mingw не збирається ціль Windows:

```bash
apt-get update -q && apt-get install -y -q --no-install-recommends libxkbcommon-x11-0 gcc-mingw-w64-x86-64
rustup target add x86_64-pc-windows-gnu
```

## Знімок вікна

```bash
cargo build -p nitor -p nitor-setup
T=$(mktemp -d)
NITOR_HOME=$T NITOR_SCREENSHOT=$T/main.png xvfb-run -a ./target/debug/nitor
NITOR_HOME=$T NITOR_SCREENSHOT=$T/settings.png NITOR_SCREENSHOT_ACTS=selectAll,settings xvfb-run -a ./target/debug/nitor
NITOR_SCREENSHOT=$T/setup.png xvfb-run -a ./target/debug/Nitor-Setup
```

- `NITOR_SCREENSHOT_ACTS` — дії через кому перед знімком. Повний список — `match` біля `NITOR_SCREENSHOT_ACTS`
  у `crates/nitor/src/main.rs`; новому вікну додайте свою дію там.
- Щоб на знімку були прилади й сцени, покладіть у `$T` свій `config.json`; зразок — у
  `.github/workflows/windows-check.yml`, крок «Вікно програми».
- Вікно запуску — `NITOR_SCREENSHOT_SPLASH=1`, а щоб воно показало оновлення —
  `NITOR_UPDATE_API=<файл latest.json> NITOR_UPDATE_ALLOW=1`.
- Попередження другої копії — `NITOR_SCREENSHOT_ALREADY=1`.
- Помилки Vulkan у журналі без відеокарти очікувані: програма переходить на Glow.

Відкрийте кожен PNG і подивіться на нього. Немає файлу — причина в `$T/nitor.log`.

## Те, що має не спрацювати

Для кожної зміни спробуйте й поганий випадок: порожній список, задовгу назву, зламаний файл. Наприклад, пошкоджені
налаштування мають відкластися в `config.broken-*.json`, а програма — відкритися:

```bash
B=$(mktemp -d); echo '{broken' > $B/config.json
NITOR_HOME=$B NITOR_SCREENSHOT=$B/bad.png xvfb-run -a ./target/debug/nitor; ls $B
```

## Чого тут не перевірити

USB-адаптер, захоплення екрана, звук, ярлики й справжнє встановлення працюють лише на Windows. Код під них
перевіряйте компіляцією (`cargo check --workspace --target x86_64-pc-windows-gnu`) і прямо скажіть користувачу, що
поведінку не перевірено. `windows-check.yml` запускає користувач.
