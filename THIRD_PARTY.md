# Сторонние проекты и лицензии

Проект стоит на открытых разработках сообщества. Используем и дорабатываем; авторство и лицензии сохраняем. Коммиты зафиксированы (см. `scripts/fetch_upstreams.ps1`).

| Проект | Автор | Лицензия | Роль | Коммит |
|---|---|---|---|---|
| [goggles-bridge](https://github.com/Ammaar-Alam/goggles-bridge) | Ammaar-Alam | GPL-3.0 | Путь A: экран ПК в Integra/Goggles 2 по USB. Кодер-фронт для пути B | `b307f4d` |
| [toolya](https://github.com/grom-labs/toolya) | grom-labs | AGPL-3.0 | Goggles 3: включение ADB по DUML (enable-план) | `62ad6ab` |
| [natartos](https://github.com/grom-labs/natartos) | grom-labs | AGPL-3.0 | Goggles 3: моды в `/vendor`, overlay | `f51ba1d` |
| Eyepiece (natartos PR #5) | zuim | AGPL-3.0 | Goggles 3: приёмник в очках + протокол EP | ветка `f51ba1d` |
| [dji-goggles3-pc-display](https://github.com/suhocki/dji-goggles3-pc-display) | suhocki | MIT | Уроки кодера (Mac-передатчик Eyepiece), эталон настроек H.264 | — |
| [dji_protocol](https://github.com/samuelsadok/dji_protocol) | samuelsadok | (без файла лицензии) | Документация протоколов DJI | — |

Из-за GPL-3.0 и AGPL-3.0 зависимостей этот репозиторий — **AGPL-3.0-or-later**. Код для очков, собранный из исходников natartos/Eyepiece, остаётся AGPL; атрибуция toolya сохраняется по их NOTICE.

Не связано с DJI.
