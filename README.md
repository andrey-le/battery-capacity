# battery-capacity

Небольшая консольная утилита для Windows, которая читает параметры
аккумулятора ноутбука через WMI. Умеет три вещи:

- **время работы** при заданной мощности: `battery.exe <divisor>`;
- **полный отчёт** обо всех доступных параметрах батареи: `battery.exe --all`
  или `battery.exe --json`;
- **мониторинг** с записью напряжения, тока и мощности в CSV раз в секунду:
  `battery.exe --monitor <секунд>`.

## Назначение

Данные берутся из пространства имён `root\WMI` напрямую через COM, без
PowerShell, `wmic.exe` и сторонних процессов. Используются пять классов
ACPI-драйвера батареи:

| Класс | Что даёт |
|---|---|
| `BatteryFullChargedCapacity` | `FullChargedCapacity` — фактическая полная ёмкость |
| `BatteryStaticData` | `DesignedCapacity`, `Chemistry`, `ManufactureDate`, `SerialNumber`, `ManufactureName`, `DeviceName`, `Technology`, `Capabilities` |
| `BatteryStatus` | `RemainingCapacity`, `Voltage`, `ChargeRate`, `DischargeRate`, `PowerOnline`, `Charging`, `Discharging`, `Critical` |
| `BatteryCycleCount` | `CycleCount` |
| `BatteryRuntime` | `EstimatedRuntime` |

Из них вычисляются производные показатели: износ, процент заряда, ток,
ёмкость в мА·ч, время до полного заряда и время работы по текущей мощности
разряда.

## Требования

- Windows 10/11 x64.
- Rust stable с target `x86_64-pc-windows-msvc`.
- Для сборки — Visual Studio 2022 Build Tools (или Visual Studio 2022) с
  компонентом «Разработка классических приложений на C++»: нужен MSVC linker
  и Windows SDK.
- Для запуска готового `battery.exe` дополнительные runtime-библиотеки не
  требуются. CRT слинкован статически, Visual C++ Redistributable не нужен.
  Используются только системные `ole32.dll`, `OLEAUT32.dll` и базовые DLL
  Windows.

## Сборка

Откройте «Developer PowerShell for VS 2022» (или выполните `vcvars64.bat` в
обычном PowerShell), перейдите в каталог проекта и выполните:

```powershell
cargo build --release
```

Готовый файл:

```text
target\release\battery.exe
```

Статическая линковка CRT включена в `.cargo/config.toml`:

```toml
[target.x86_64-pc-windows-msvc]
rustflags = ["-C", "target-feature=+crt-static"]
```

Проверить зависимости готового файла можно командой:

```powershell
dumpbin /dependents target\release\battery.exe
```

В списке не должно быть `VCRUNTIME140.dll`, `MSVCP140.dll` или `ucrtbase.dll`.

## Использование

```text
battery.exe <divisor>              время работы при заданной мощности (мВт)
battery.exe --all [divisor]        полный отчёт о батарее
battery.exe --json [divisor]       полный отчёт в формате JSON
battery.exe --monitor [секунд]     отчёт, экран и CSV раз в секунду
battery.exe --debug                сырые значения BatteryStatus
battery.exe --help                 справка
battery.exe --version              версия программы
```

### Режим времени работы

Делитель — потребляемая мощность в мВт. Результат — время работы в часах:

```powershell
battery.exe 20737
```

```text
2.35 часов (2 ч 21 мин)
```

Формула: `FullChargedCapacity (mWh) / divisor (mW) = часы работы`.

Если делитель не является потребляемой мощностью в мВт, число всё равно
форматируется как часы, но физический смысл результата зависит от делителя.

### Полный отчёт

```powershell
battery.exe --all
```

```text
Аккумулятор: ACPI\PNP0C0A\0_0
Полная ёмкость: 48732 mWh
Проектная ёмкость: 57000 mWh
Износ: 85.5 %
Текущий заряд: 30120 mWh (61.8 %)
Напряжение: 12400 mV
Мощность разряда: 12500 mW
Мощность заряда: 0 mW
Ток: 1008.1 mA
Ёмкость: 2429.0 mAh
Питание: батарея
Заряд: нет
Разряд: идёт
Критично: нет
Циклы: 120
Оценка драйвера: 2.41 часов (2 ч 25 мин)
До полного заряда: —
Время по разряду: 2.41 часов (2 ч 25 мин)
Химия: LION
Дата выпуска: 2021-03-01
Серийный номер: 1234
Производитель: SDI
Модель: DELL
Время при 20737 mW: 2.35 часов (2 ч 21 мин)
```

Недоступные поля печатаются как `—`. Если передан делитель, добавляется
последняя строка с временем работы при этой мощности.

### JSON

```powershell
battery.exe --json 20737
```

```json
{
  "instance_name": "ACPI\\PNP0C0A\\0_0",
  "full_charged_capacity_mwh": 48732,
  "designed_capacity_mwh": 57000,
  "wear_percent": 85.5,
  "remaining_capacity_mwh": 30120,
  "charge_percent": 61.8,
  "voltage_mv": 12400,
  "charge_rate_mw": 0,
  "discharge_rate_mw": 12500,
  "current_ma": 1008.1,
  "capacity_mah": 2429.0,
  "power_online": false,
  "charging": false,
  "discharging": true,
  "critical": false,
  "cycle_count": 120,
  "estimated_runtime_s": 8670,
  "chemistry": "LION",
  "chemistry_raw": 1313818956,
  "manufacture_date": "2021-03-01",
  "serial_number": "1234",
  "manufacture_name": "SDI",
  "device_name": "DELL",
  "technology": 0,
  "capabilities": 0,
  "capacity_relative": false,
  "divisor": 20737,
  "runtime_hours": 2.35,
  "time_to_full_hours": null,
  "runtime_from_rate_hours": 2.41
}
```

Набор ключей фиксирован: отсутствующее значение — `null`, а не пропущенный
ключ. `divisor` и `runtime_hours` равны `null`, если делитель не передан.

| Ключ | Единицы | Источник |
|---|---|---|
| `instance_name` | — | `InstanceName` |
| `full_charged_capacity_mwh` | мВт·ч | `BatteryFullChargedCapacity` |
| `designed_capacity_mwh` | мВт·ч | `BatteryStaticData.DesignedCapacity` |
| `wear_percent` | % | `full / designed × 100` |
| `remaining_capacity_mwh` | мВт·ч | `BatteryStatus.RemainingCapacity` |
| `charge_percent` | % | `remaining / full × 100` |
| `voltage_mv` | мВ | `BatteryStatus.Voltage` |
| `charge_rate_mw` / `discharge_rate_mw` | мВт | `BatteryStatus` |
| `current_ma` | мА | `rate / voltage × 1000` |
| `capacity_mah` | мА·ч | `remaining / voltage × 1000` |
| `power_online`, `charging`, `discharging`, `critical` | bool | `BatteryStatus` |
| `cycle_count` | циклы | `BatteryCycleCount` |
| `estimated_runtime_s` | с | `BatteryRuntime` |
| `chemistry` | строка | `Chemistry`, декодированный код |
| `chemistry_raw` | uint32 | `Chemistry` как есть |
| `manufacture_date`, `serial_number`, `manufacture_name`, `device_name` | строки | `BatteryStaticData` |
| `technology`, `capabilities` | uint32 | `BatteryStaticData` |
| `capacity_relative` | bool | флаг `BATTERY_CAPACITY_RELATIVE` |
| `divisor` | — | аргумент командной строки |
| `runtime_hours` | ч | `full / divisor` |
| `time_to_full_hours` | ч | `(full − remaining) / charge_rate` |
| `runtime_from_rate_hours` | ч | `remaining / discharge_rate` |

### Мониторинг в CSV

```powershell
battery.exe --monitor 60
battery.exe --monitor
```

Программа печатает отчёт о батарее, создаёт CSV-файл с именем по текущей дате
и времени и раз в секунду выводит замер на экран и дописывает его в файл.
С числом секунд сбор идёт, пока не истекут секунды или пока не нажат Ctrl-C;
без числа (`--monitor`) — только до Ctrl-C.

```text
Мониторинг: battery-2026-12-24_12-12-07.csv (60 с, Ctrl-C — остановить)
Время                Напряжение         Ток   Мощность  Состояние
2026-12-24 12:12:07    12400 mV   1008.1 mA   12500 mW  норма
2026-12-24 12:12:08    12380 mV   1010.5 mA   12510 mW  норма
2026-12-24 12:12:09    11300 mV           —          —  переход
...
Готово: 60 строк за 60.0 с → battery-2026-12-24_12-12-07.csv (пропущено: 0 невалидных, 1 переходных)
```

`--monitor 0` — то же, что `--monitor` без числа: до Ctrl-C.

#### Состояния замера

| Состояние | Когда | Что попадает в CSV |
|---|---|---|
| `норма` | все значения есть и согласованы | напряжение, ток, мощность |
| `невалидно` | сентинель (`0x80000000` для скорости, `0xFFFFFFFF` для ёмкости и напряжения), пропуск или значение вне разумного диапазона | только достоверные поля, остальные пустые |
| `переход` | флаги противоречат друг другу при переключении питания: `Charging` и `Discharging` одновременно, `PowerOnline=true` при разряде, `PowerOnline=false` при заряде | пустые поля |

Сентинели ACPI — `0x80000000` (`-2147483648`) для скорости и `0xFFFFFFFF` для
ёмкости и напряжения — отбрасываются до любых вычислений, поэтому в CSV
больше не появляются `-2147483648 mW` и производные «дикие» токи вроде
`-189958748.2 mA`.

При смене состояния в stderr печатается диагностика с сырыми значениями:

```text
battery: невалидно — Voltage=11300 mV, ChargeRate=0 mW, DischargeRate=-2147483648 mW, Charging=false, Discharging=true, PowerOnline=false
battery: телеметрия восстановлена
```

Строка в CSV при этом остаётся (с пустыми полями), чтобы не рвался временной
ряд, а в итоговой строке выводится число пропущенных замеров.

Файл создаётся в текущем каталоге. Формат:

```csv
timestamp,voltage_mv,current_ma,power_mw
2026-12-24 12:12:07,12400,1008.1,12500
2026-12-24 12:12:08,12380,1010.5,12510
```

- `timestamp` — локальное время, `ГГГГ-ММ-ДД ЧЧ:ММ:СС`;
- `voltage_mv` — напряжение, мВ;
- `current_ma` — ток, мА;
- `power_mw` — мощность, мВт.

**Знак:** при разряде (ноутбук работает от батареи) ток и мощность
положительные, при заряде — отрицательные. Направление берётся из флагов
`Charging`/`Discharging` класса `BatteryStatus`, а не из знака сырого
значения, поэтому драйверу можно доверять.

Если очередной замер не удался (например, `BatteryStatus` временно недоступен),
в строке остаются пустые поля. Если класс `BatteryStatus` недоступен с самого
начала, программа завершается с кодом 10, не создавая файл.

### Диагностика: --debug

```powershell
battery.exe --debug
battery.exe --monitor --debug
battery.exe --all --debug
```

`--debug` показывает `BatteryStatus` без фильтрации — ровно так, как его отдал
драйвер, с пометками сентинелей:

```text
BatteryStatus (сырые значения WMI, без фильтрации):
  InstanceName:   ACPI\PNP0C0A\0_0
  Voltage:        11300 mV
  ChargeRate:     0 mW
  DischargeRate:  -2147483648 mW  ← BATTERY_UNKNOWN_RATE (0x80000000)
  Charging:       false
  Discharging:    true
  PowerOnline:    false
```

Это нужно, чтобы отличить «поле врёт» от «поле пустое»: после фильтрации
`0`, `0x80000000` и отсутствующее свойство выглядят одинаково.

- `--debug` — разовый дамп и выход;
- `--monitor --debug` — дамп после каждого замера (строка `raw:` под таблицей);
- `--all --debug` — отчёт и дамп под ним;
- с `--json` несовместим, чтобы JSON оставался валидным.

## Обработка ошибок

Все диагностические сообщения выводятся в stderr. При любой ошибке программа
возвращает ненулевой exit code; при успехе — `0`.

| Ситуация | Exit code | Сообщение |
|---|---:|---|
| Аргумент не передан | 2 | Ошибка использования |
| Передано несколько аргументов | 2 | Ошибка использования |
| Неизвестный параметр | 2 | Ошибка использования |
| `--all` и `--json` одновременно | 2 | Ошибка использования |
| `--monitor` вместе с `--all`, `--json` или делителем | 2 | Ошибка использования |
| `--debug` вместе с `--json` или делителем | 2 | Ошибка использования |
| Аргумент не является числом | 3 | Ошибка аргумента |
| `--monitor` с нецелым или отрицательным значением | 3 | Ошибка аргумента |
| Аргумент равен NaN или Infinity | 3 | Ошибка аргумента |
| Делитель равен нулю | 4 | Ошибка деления |
| Аккумулятор не обнаружен | 5 | Сообщение об отсутствии батареи |
| WMI недоступен или запрос не выполнен | 6 | Ошибка получения данных |
| Ёмкость равна нулю, отсутствует или некорректна | 7 | Ошибка данных |
| Результат деления не является конечным числом | 8 | Ошибка вычисления |
| Не удалось записать результат в stdout | 9 | Ошибка вывода |
| Не удалось создать или записать CSV | 10 | Ошибка мониторинга |
| Не удалось получить сырые значения | 10 | Ошибка диагностики |

В режимах `--all` и `--json` отсутствие отдельного поля не является ошибкой:
оно выводится как `—` или `null`. Ошибкой считается только отсутствие самой
батареи (exit 5) или сбой WMI (exit 6).

Примеры:

```text
> battery.exe
battery: ошибка использования: не передан обязательный аргумент <divisor>
Использование:
  battery.exe <divisor>
  battery.exe --all [divisor]
  battery.exe --json [divisor]
  battery.exe --help

> battery.exe 0
battery: ошибка деления: делитель не должен быть равен нулю

> battery.exe abc
battery: ошибка аргумента: "abc" не является числом с плавающей точкой
```

## Как это работает

Программа не вызывает PowerShell, `wmic.exe` или другие сторонние процессы.
Данные читаются непосредственно из Rust через Windows COM/WMI API. Внешние
крейты не используются: COM-интерфейсы объявлены в `battery.rs` напрямую через
FFI, поэтому сборка не требует загрузки зависимостей из сети.

1. `CoInitializeEx` инициализирует COM.
2. `CoCreateInstance(CLSID_WbemLocator)` создаёт `IWbemLocator`.
3. `IWbemLocator::ConnectServer` подключается к пространству имён `ROOT\WMI`.
4. `IWbemServices::ExecQuery` выполняет запросы вида:

   ```sql
   SELECT FullChargedCapacity, InstanceName FROM BatteryFullChargedCapacity
   SELECT RemainingCapacity, Voltage, ... FROM BatteryStatus
   SELECT DesignedCapacity, Chemistry, ... FROM BatteryStaticData
   SELECT CycleCount FROM BatteryCycleCount
   SELECT EstimatedRuntime FROM BatteryRuntime
   ```

5. `IEnumWbemClassObject::Next` перебирает экземпляры; отсутствующий класс
   (например, `BatteryCycleCount` на старом драйвере) даёт пустой список, а не
   ошибку.
6. `IWbemClassObject::Get` читает свойства; `VARIANT` приводится к `u32`,
   `i64`, `bool` или строке в зависимости от типа.
7. Экземпляры соседних классов сопоставляются с основной батареей по
   `InstanceName`, чтобы при нескольких аккумуляторах не смешать данные.
8. Результат либо делится на аргумент, либо рендерится в текст или JSON.
9. В режиме `--monitor` раз в секунду выполняется запрос к `BatteryStatus`,
   замер печатается на экран, строка дописывается в CSV и сразу сбрасывается
   на диск. Ctrl-C перехватывается через `SetConsoleCtrlHandler`, цикл
   завершается штатно и файл закрывается.

## Тесты

```powershell
cargo test
```

Тесты покрывают:

- разбор аргументов: делитель, `--all`, `--json`, `--help`, `--version`,
  неизвестные флаги, лишние аргументы, `NaN`/`Infinity`, ноль и `-0`;
- деление на целое и дробное число, нулевую ёмкость, неконечный результат;
- декодирование `VARIANT`: целые со знаком и без, `VT_BOOL`, `BSTR`,
  отсутствующие и неподдерживаемые типы;
- производные метрики: износ, процент заряда, ток, мА·ч, время до полного
  заряда, время по разряду, флаг относительной ёмкости, декодирование
  `Chemistry`;
- форматирование часов и минут, включая округление и отрицательные значения;
- рендеринг отчёта: наличие строк, прочерки для отсутствующих полей,
  предупреждение о `BATTERY_CAPACITY_RELATIVE`;
- JSON: фиксированный набор ключей, `null` для отсутствующих значений,
  экранирование `\` и управляющих символов;
- мониторинг: знак тока и мощности при заряде и разряде, форматирование
  строки CSV и строки для экрана, пустые поля, метка времени и имя файла,
  запись заголовка и строк, защита от перезаписи существующего файла;
- телеметрия: сентинели `0x80000000`/`0xFFFFFFFF` не дают «диких» тока и
  мощности, значения вне диапазона отбрасываются, противоречивые флаги
  помечаются как переходные, счётчики пропущенных замеров;
- диагностика: сырой дамп помечает сентинели, показывает обычные и
  отсутствующие значения, разбор `--debug` в комбинациях с другими ключами.

## Ручная проверка на ноутбуке

1. Соберите `battery.exe`.
2. Сравните отчёт с WMI и с отчётом Windows:

   ```powershell
   Get-CimInstance -Namespace root\WMI -ClassName BatteryFullChargedCapacity
   Get-CimInstance -Namespace root\WMI -ClassName BatteryStaticData
   Get-CimInstance -Namespace root\WMI -ClassName BatteryStatus
   powercfg /batteryreport /output battery-report.html
   ```

   На некоторых системах для `powercfg /batteryreport` требуются права
   администратора.

3. Проверьте расчёт времени работы. Например, для ёмкости 48 732 mWh и
   делителя 20 737 (потребление в мВт):

   ```powershell
   .\target\release\battery.exe 20737
   ```

   Ожидаемый вывод:

   ```text
   2.35 часов (2 ч 21 мин)
   ```

4. Сверьте `wear_percent` с `Full Charge Capacity / Design Capacity` из
   `battery-report.html`.

## Структура проекта

```text
battery-capacity/
├── .cargo/
│   └── config.toml      # статическая линковка CRT
├── Cargo.toml
├── README.md
└── src/
    ├── main.rs          # аргументы, вычисление, вывод
    ├── battery.rs       # COM/WMI: подключение, запросы, чтение VARIANT
    ├── report.rs        # сбор параметров и производные метрики
    ├── render.rs        # текстовый отчёт и JSON
    ├── monitor.rs       # периодический замер и запись CSV
    ├── debug.rs         # сырой дамп BatteryStatus
    └── error.rs         # типы ошибок и exit codes
```

## Ограничения

- WMI-служба `Winmgmt` должна быть запущена.
- Доступ к пространству имён `root\WMI` может быть ограничен групповой
  политикой или правами пользователя; в этом случае программа сообщит об
  ошибке WMI.
- Набор классов и свойств зависит от ACPI-драйвера и прошивки батареи.
  `BatteryCycleCount` и `BatteryRuntime` есть не на всех машинах.
- Единицы измерения задаёт драйвер. Если в `Capabilities` выставлен флаг
  `BATTERY_CAPACITY_RELATIVE` (`0x80000000`), ёмкость относительная, а не в
  мВт·ч; отчёт выводит предупреждение, а `capacity_relative` в JSON равен
  `true`.
- Значение `FullChargedCapacity`, равное `0`, считается отсутствующим: некоторые
  драйверы возвращают `0`, если батарея не отдаёт данные.
- `EstimatedRuntime`, равный `0` или `0xFFFFFFFF`, означает «оценки нет» и
  выводится как `—`/`null`.
- Сентинели ACPI (`0x80000000` для скорости, `0xFFFFFFFF` для ёмкости и
  напряжения) считаются отсутствующими значениями и не участвуют в расчётах.
- В `--monitor` замеры с сентинелями, пропусками или противоречивыми флагами
  помечаются как `невалидно`/`переход` и пишутся в CSV с пустыми полями.
- `Chemistry` — упакованный четырёхсимвольный код (little-endian): `LION`,
  `NIMH` и т.п. Если код непечатаемый, выводится только `chemistry_raw`.
- `ManufactureDate` некоторые производители маскируют звёздочками.
- При нескольких аккумуляторах отчёт строится по первому экземпляру
  `BatteryFullChargedCapacity`; остальные классы сопоставляются с ним по
  `InstanceName`.
- В режиме `--monitor` файл создаётся в текущем каталоге, поэтому каталог
  должен быть доступен для записи.
- Для мониторинга нужен класс `BatteryStatus`: без него режим завершается
  ошибкой, а не пишет пустой файл.
- Вывод человекочитаемый (`2.35 часов (2 ч 21 мин)`), а не машинное число.
  Для скриптов используйте `--json` или WMI-запрос напрямую.
