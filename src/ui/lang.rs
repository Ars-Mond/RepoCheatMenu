//! Interface strings in every supported language.

use crate::settings::Language;

/// Declares [`Text`] and its translations from a `Key => (english, russian)` table.
macro_rules! texts {
    ($( $key:ident => ($en:literal, $ru:literal), )*) => {
        /// Identifier of a translatable interface string.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Text {
            $( $key, )*
        }

        impl Text {
            /// Every key, for completeness checks.
            #[cfg(test)]
            const ALL: &'static [Text] = &[$( Text::$key, )*];

            /// Returns the string in `lang`.
            pub(crate) fn get(self, lang: Language) -> &'static str {
                match (self, lang) {
                    $(
                        (Text::$key, Language::English) => $en,
                        (Text::$key, Language::Russian) => $ru,
                    )*
                }
            }
        }
    };
}

texts! {
    TabStats => ("Stats", "Статы"),
    TabEntities => ("Entities", "Существа"),
    TabVision => ("Vision", "Зрение"),
    TabValuables => ("Valuables", "Ценности"),
    TabItems => ("Items", "Предметы"),
    TabLevel => ("Level", "Уровень"),
    TabMisc => ("Miscellaneous", "Разное"),
    TabCosmetics => ("Cosmetics", "Косметика"),
    TabSettings => ("Settings", "Настройки"),

    Health => ("HEALTH", "ЗДОРОВЬЕ"),
    Godmode => ("Godmode", "Бессмертие"),
    HealToMax => ("Heal to max", "Исцелиться на максимум"),
    CurrentHealth => ("Current health", "Текущее здоровье"),
    NotInGame => ("Not in a level", "Не в уровне"),

    Movement => ("MOVEMENT", "ПЕРЕДВИЖЕНИЕ"),
    InfiniteStamina => ("Infinite stamina", "Стамина не кончается"),
    Default => ("Default", "Обычная"),
    WalkingSpeed => ("Walking speed", "Скорость ходьбы"),
    RunningSpeed => ("Running speed", "Скорость бега"),
    CrouchingSpeed => ("Crouching speed", "Скорость ползания"),
    InfiniteJumps => ("Infinite jumps", "Бесконечные прыжки"),
    DontTumble => ("Don't tumble", "Не падать"),
    DontTumbleHint => ("Disable tumbling from external sources", "Отключает падение от внешних источников"),

    Grab => ("GRAB", "ЗАХВАТ"),
    HighStrength => ("High strength", "Большая сила"),
    GrabStrength => ("Strength", "Сила"),
    GrabStrengthHint => ("The game starts at 1x; each strength upgrade adds 0.2x", "В игре сила начинается с 1x, каждое улучшение силы добавляет 0.2x"),
    AvailableIfHost => ("Available if you are host", "Доступно, если вы хост"),
    HostOnly => ("Host only", "Только хост"),
    UnlimitedRange => ("Unlimited range", "Неограниченная дальность"),
    NoOvercharge => ("No overcharge", "Нет перегрузки"),

    Powerups => ("POWERUPS", "УЛУЧШЕНИЯ"),
    AutoApplyUpgrades => ("Automatically apply upgrades", "Автоматически применять улучшения"),
    ChooseUpgrades => ("Choose upgrades", "Выбрать улучшения"),
    ManualApplication => ("Manual application", "Ручное применение"),
    NothingAvailable => ("Nothing available", "Ничего нет"),
    CrouchRest => ("Crouch rest", "Восст. в приседе"),
    ExtraJump => ("Extra jump", "Доп. прыжок"),
    Range => ("Range", "Дальность"),
    SprintSpeed => ("Sprint speed", "Скорость бега"),
    Stamina => ("Stamina", "Выносливость"),
    Strength => ("Strength", "Сила"),
    Launch => ("Launch", "Запуск"),
    Wings => ("Wings", "Крылья"),
    HealthUpgrade => ("Health", "Здоровье"),
    PlayersCount => ("Players count", "Счётчик игроков"),
    Climb => ("Climb", "Карабканье"),
    HeadBattery => ("Head battery", "Заряд головы"),
    Unknown => ("Unknown", "Неизвестное"),

    HealthPacks => ("HEALTH PACKS", "АПТЕЧКИ"),
    ApplyAidKit => ("Apply an available aid kit to yourself", "Применить на себя доступную аптечку"),
    Small => ("Small", "Маленькая"),
    Medium => ("Medium", "Средняя"),
    Large => ("Large", "Большая"),

    Enemies => ("ENEMIES", "ВРАГИ"),
    Spawn => ("Spawn", "Заспавнить"),
    KillAllEnemies => ("Kill all enemies", "Убить всех врагов"),
    NoAggro => ("Enemies ignore me", "Враги не видят меня"),
    NoGrabLimit => ("No grab time limitation", "Можно держать вечно"),
    DisplayThroughWalls => ("Display through walls", "Отображать через стены"),

    Players => ("PLAYERS", "ИГРОКИ"),
    Esp => ("ESP", "ESP"),
    EspOff => ("Off", "Выкл"),
    EspLabel => ("Text", "Текст"),
    EspBox => ("Box", "Рамка"),
    EspLabelBox => ("Text + box", "Текст + рамка"),
    EspXRay => ("X-ray", "Рентген"),
    EspLabelXRay => ("Text + X-ray", "Текст + рентген"),
    Tumble => ("Tumble", "Уронить"),
    Kill => ("Kill", "Убить"),
    Revive => ("Revive", "Воскресить"),
    VoiceChat => ("Voice chat", "Голосовой чат"),
    Alive => ("Alive", "Живых"),
    Dead => ("Dead", "Мёртвых"),

    View => ("VIEW", "ОБЗОР"),
    BetterVision => ("Better vision", "Улучшенное зрение"),
    ThirdPerson => ("Third person", "Третье лицо"),
    FieldOfView => ("Field of view", "Поле зрения"),
    Flashlight => ("FLASHLIGHT", "ФОНАРИК"),
    LightIntensity => ("Light intensity", "Яркость света"),
    IlluminationAngle => ("Illumination angle", "Угол освещения"),
    WorksWhileCrouching => ("Works while crouching", "Работает в приседе"),
    DeadHead => ("DEAD HEAD", "МЁРТВАЯ ГОЛОВА"),
    MaxBatteryHead => ("Max battery", "Полный заряд"),

    Visuals => ("VISUALS", "ВИЗУАЛ"),
    WithinSelectedDistance => ("Within the selected distance", "В пределах выбранной дистанции"),
    DisplayDistance => ("Display distance", "Дистанция отображения"),
    Meters => ("m", "м"),
    Value => ("VALUE", "ЦЕНА"),
    NoDamageValuables => ("Valuables don't get damage", "Ценности не получают повреждений"),
    ChangeValue => ("Change value of all valuables:", "Изменить цену всех ценностей:"),
    ToZero => ("To zero", "На ноль"),
    ToMax => ("To max", "На максимальную"),
    Extraction => ("EXTRACTION POINTS", "ТОЧКИ СБОРА"),
    FreezeExtract => ("Freeze auto-extract", "Заморозить экстракт"),
    ActivateNext => ("Activate next", "Активировать следующую точку"),
    SpawnHeader => ("SPAWN", "СПАВН"),
    StartingValue => ("Starting value", "Начальная цена"),
    ValueHint => ("e.g. 1000 (0 = random)", "например 1000 (0 = случайно)"),

    Guns => ("GUNS", "ОРУЖИЕ"),
    MaxBatteryGun => ("Max battery", "Максимальная батарея"),
    LaserCrosshair => ("Laser crosshair", "Лазерный прицел"),

    General => ("GENERAL", "ОБЩЕЕ"),
    LevelsCompleted => ("Number of levels completed", "Количество пройденных уровней"),
    NextLevel => ("Go to next level", "Перейти на следующий уровень"),
    RevealMap => ("Reveal map", "Раскрыть карту"),
    RevealMapHint => ("Removes the cover from unexplored rooms on your map. Only you see it; entering a room still gives scouting points", "Убирает заливку неисследованных комнат на вашей карте. Видите только вы; вход в комнату по-прежнему даёт очки разведки"),
    MapFilter => ("MAP FILTER", "ФИЛЬТР КАРТ"),
    MapFilterHint => ("Select maps that will not be chosen. Available if you are host", "Выберите карты, которые не будут выпадать. Доступно, если вы хост"),

    Truck => ("TRUCK", "ФУРГОН"),
    TeleportTruck => ("Teleport to truck", "Телепортироваться в фургон"),
    Cosmetics => ("COSMETICS", "КОСМЕТИКА"),
    UnlockAll => ("Unlock all", "Открыть все"),
    ResetCosmetic => ("Reset collection", "Сбросить коллекцию"),
    RemoveCosmeticLimit => ("Remove extraction limit", "Снять лимит выноса"),
    EnableBeforeLevel => ("Enable before entering a level", "Включать до входа в уровень"),
    CosmeticBoxesEsp => ("Cosmetic boxes ESP", "Подсветка коробок"),
    TeleportFarthestBox => ("Teleport farthest box", "Телепортировать дальнюю коробку"),
    CosmeticBox => ("Cosmetic box", "Коробка косметики"),
    RarityCommon => ("Common", "Обычная"),
    RarityUncommon => ("Uncommon", "Необычная"),
    RarityRare => ("Rare", "Редкая"),
    RarityUltraRare => ("Ultra rare", "Очень редкая"),
    Tokens => ("TOKENS", "ТОКЕНЫ"),
    TokensHint => ("Tokens are spent at the cosmetic machine in the shop", "Токены тратятся в автомате косметики в магазине"),
    Rarity => ("Rarity", "Редкость"),
    TokenCount => ("Count", "Количество"),
    AddTokens => ("Add tokens", "Добавить токены"),
    RemoveLastToken => ("Remove last token", "Убрать последний"),
    Skins => ("SKINS", "СКИНЫ"),
    UnlockedCount => ("Unlocked", "Открыто"),
    SearchHint => ("search", "поиск"),
    AllRarities => ("All rarities", "Все редкости"),
    OnlyLocked => ("Only locked", "Только закрытые"),
    HideUnfinished => ("Hide non-final", "Скрыть не финальные"),
    UnfinishedHint => ("Hides cosmetics whose development stage is not Finalized. It is only a label of the developers: the game neither hides them nor keeps them out of the cosmetic machine", "Скрывает косметику со статусом разработки не Finalized. Это лишь пометка разработчиков: игра такую косметику не скрывает и может выдать её в автомате"),
    UnlockedMark => ("unlocked", "открыт"),
    SelectShown => ("Select shown", "Выбрать показанные"),
    ClearSelection => ("Clear selection", "Снять выбор"),
    UnlockSelected => ("Unlock selected", "Открыть выбранные"),
    Backup => ("BACKUP", "РЕЗЕРВНАЯ КОПИЯ"),
    BackupCreate => ("Back up collection", "Сделать бэкап коллекции"),
    OpenBackupFolder => ("Open backups folder", "Открыть папку с бэкапами"),
    Restore => ("Restore", "Откатить"),
    RestoreHint => ("Replaces the collection with the selected backup; the current collection is backed up first", "Заменяет коллекцию выбранным бэкапом; текущая коллекция перед этим сохраняется в бэкап"),
    BackupCreated => ("Backup created", "Бэкап создан"),
    BackupRestored => ("Restored", "Восстановлено"),
    PreviousSavedAs => ("Previous collection saved as", "Прежняя коллекция сохранена как"),
    CosmeticsNotLoaded => ("The cosmetics collection is not loaded yet", "Коллекция косметики ещё не загружена"),
    Currency => ("CURRENCY", "ДЕНЬГИ"),
    Current => ("Current", "Текущее"),
    Set => ("Set", "Установить"),
    CurrencyHint => ("e.g. 99999", "например 99999"),

    SettingsHeader => ("SETTINGS", "НАСТРОЙКИ"),
    Language => ("Language", "Язык"),
    MenuHotkey => ("Open / close menu", "Открыть / закрыть меню"),
    PressAnyKey => ("Press any key...", "Нажмите клавишу..."),
    NoHotkey => ("no key", "нет клавиши"),
    FreezeHotkeyHint => ("Hotkey that freezes or unfreezes extraction, also while the menu is closed. Click and press a key; Escape cancels", "Клавиша, которая замораживает и размораживает экстрактор, в том числе при закрытом меню. Нажмите и выберите клавишу; Escape отменяет"),
    ClearHotkey => ("Remove the hotkey", "Убрать клавишу"),
    DarkenBackground => ("Darken the screen behind the menu", "Затемнять экран позади меню"),
    CloseOnEscape => ("Close the menu with Escape", "Закрывать меню клавишей Escape"),
    EspColors => ("ESP COLORS AND TEXT", "ЦВЕТА И ТЕКСТ ESP"),
    ColorEnemies => ("Enemies", "Враги"),
    ColorPlayers => ("Players", "Игроки"),
    ColorValuables => ("Valuables", "Ценности"),
    ColorExtractionActive => ("Active extraction point", "Активная точка сдачи"),
    ColorExtractionInactive => ("Inactive extraction point", "Неактивная точка сдачи"),
    ColorTruck => ("Truck", "Грузовик"),
    LabelSize => ("Text size", "Размер текста"),
    ResetColors => ("Reset colors", "Сбросить цвета"),

    Profile => ("PROFILE", "ПРОФИЛЬ"),
    SaveAs => ("Save as", "Сохранить как"),
    ProfileNameHint => ("profile name", "имя профиля"),
    Load => ("Load", "Загрузить"),
    Save => ("Save", "Сохранить"),
    Delete => ("Delete", "Удалить"),
    ResetDefaults => ("Reset to defaults", "Сбросить настройки"),
    DefaultHint => ("Profile 'default' is loaded on startup", "Профиль 'default' грузится при запуске"),
    InvalidProfileName => ("Use letters, digits, spaces, '-' and '_'", "Допустимы буквы, цифры, пробел, '-' и '_'"),
    Saved => ("Saved", "Сохранено"),
    Loaded => ("Loaded", "Загружено"),
    Deleted => ("Deleted", "Удалено"),
    Failed => ("Failed", "Ошибка"),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_translated() {
        for &text in Text::ALL {
            for lang in Language::ALL {
                assert!(!text.get(lang).is_empty(), "{text:?} is empty in {lang:?}");
            }
        }
        assert_ne!(
            Text::Godmode.get(Language::English),
            Text::Godmode.get(Language::Russian)
        );
    }
}
