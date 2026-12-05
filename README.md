# ecomode

Лёгкая CLI-утилита на **Rust** для включения режима экономии энергии на Linux: ограничивает частоту, профили и энергопотребление **CPU** и **GPU**, а при выключении аккуратно возвращает прежние значения.

## Возможности

- **CPU**:
  - **Intel** (`intel_pstate`, `intel_cpufreq`, `intel-rapl`): governor, макс. частота, `max_perf_pct`, `no_turbo`, RAPL power limit.
  - **AMD** (`amd_pstate`, `acpi-cpufreq`, `amd_energy`): governor, макс. частота, `boost`, `energy_performance_preference` (`power`), а также лимит мощности через `ryzenadj` (если установлен).
  - **ARM / big.LITTLE / SBC** (`/sys/devices/system/cpu/cpufreq/policy*`): поддержка гетерогенных кластеров (частота автоматически зажимается в пределах каждого кластера/политики).
- **GPU**:
  - **AMD** (`amdgpu` sysfs): `power_dpm_force_performance_level` (`low`/`auto`/`high`) и лимит мощности в Ваттах (`power1_cap`).
  - **NVIDIA** (`nvidia-smi`): лимит мощности в Ваттах (`nvidia-smi -pl`).
  - **Intel iGPU** (`i915` / `xe`): ограничение частоты (`gt_max_freq_mhz`).
  - **ARM GPU** (`/sys/class/devfreq/*` — Mali, Panfrost, Adreno, Lima, VideoCore и др.): `governor` и `max_freq`.
- **Инициализация без демонов и с поддержкой разных init-систем**:
  - Работает напрямую через `sysfs` (не требует `systemd` или `power-profiles-daemon`).
  - В комплекте готовые сервисы для **systemd**, **dinit**, **s6**, **OpenRC**, **runit** и **SysVinit** (`contrib/init/`).
- **Безопасный откат**: перед применением ограничений сохраняет текущие параметры в `~/.local/state/ecomode/state.json` и восстанавливает их по `ecomode off`.

## Установка

Требуется установленный Rust (`cargo`):

```bash
git clone https://github.com/pon4ikisdonut/ecomode.git
cd ecomode
./install.sh
```

По умолчанию бинарник ставится в `~/.local/bin/ecomode`. Для общесистемной установки в `/usr/local/bin/ecomode` (нужно для автозапуска через init-сервисы):

```bash
sudo ./install.sh --system
```

## Использование

```bash
ecomode on          # Включить режим экономии (запросит sudo для записи в /sys)
ecomode off         # Выключить и вернуть исходные настройки
ecomode toggle      # Переключить (вкл / выкл)
ecomode status      # Показать текущее состояние CPU, GPU и init-системы
```

### Быстрая настройка параметров

Менять параметры можно **напрямую** или через `ecomode config <параметр> <значение>` (если `ecomode` уже включён — изменения применятся сразу):

```bash
ecomode cpu_freq 2200      # Макс. частота CPU в МГц
ecomode cpu_pl 45          # Лимит мощности CPU в Ваттах (RAPL / ryzenadj)
ecomode cpu_gov powersave  # Governor CPU (powersave, schedutil, conservative...)
ecomode cpu_perf 65        # Макс. производительность Intel P-State (%)
ecomode cpu_turbo off      # Turbo Boost (on / off)

ecomode gpu_pl 65          # Лимит мощности GPU в Ваттах (AMD / NVIDIA)
ecomode gpu_dpm low        # Профиль AMD GPU (low / auto / high)
ecomode gpu_freq 600       # Макс. частота GPU в МГц (Intel iGPU / ARM devfreq)
```

Чтобы `ecomode` не трогал какой-то параметр, передай `null`:

```bash
ecomode cpu_pl null
```

### Работа с конфигом

Конфиг хранится в `~/.config/ecomode/config.json`:

```bash
ecomode config             # Показать текущие настройки и пределы железа
ecomode config edit        # Открыть конфиг в $EDITOR
ecomode config reset       # Сбросить настройки по умолчанию
```

## Автозапуск (init-системы)

Предварительно установи бинарник в `/usr/local/bin/ecomode` (`sudo ./install.sh --system`).

- **systemd**:
  ```bash
  sudo cp contrib/init/systemd/ecomode.service /etc/systemd/system/
  sudo systemctl enable --now ecomode.service
  ```
- **dinit** (Artix / Chimera):
  ```bash
  sudo cp contrib/init/dinit/ecomode /etc/dinit.d/
  sudo dinitctl enable ecomode
  ```
- **s6** (`s6-rc`):
  ```bash
  sudo cp -r contrib/init/s6/ecomode /etc/s6/sv/ecomode
  sudo s6-rc-bundle-update add default ecomode
  ```
- **OpenRC**:
  ```bash
  sudo install -Dm755 contrib/init/openrc/ecomode /etc/init.d/ecomode
  sudo rc-update add ecomode default
  ```
- **runit**:
  ```bash
  sudo cp -r contrib/init/runit/ecomode /etc/runit/sv/ecomode
  sudo ln -s /etc/runit/sv/ecomode /run/runit/service/
  ```
- **SysVinit**:
  ```bash
  sudo install -Dm755 contrib/init/sysvinit/ecomode /etc/init.d/ecomode
  sudo update-rc.d ecomode defaults
  ```

## Лицензия

MIT
