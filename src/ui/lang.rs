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
    TabPlayer => ("Player", "Игрок"),
    TabVision => ("Vision", "Зрение"),
    TabSettings => ("Settings", "Настройки"),

    Health => ("HEALTH", "ЗДОРОВЬЕ"),
    Godmode => ("Godmode", "Бессмертие"),
    HealToMax => ("Heal to max", "Исцелиться на максимум"),
    CurrentHealth => ("Current health", "Текущее здоровье"),
    NotInGame => ("Not in a level", "Не в уровне"),

    Movement => ("MOVEMENT", "ПЕРЕДВИЖЕНИЕ"),
    InfiniteStamina => ("Infinite stamina", "Стамина не кончается"),
    WalkingSpeed => ("Walking speed", "Скорость ходьбы"),
    RunningSpeed => ("Running speed", "Скорость бега"),
    CrouchingSpeed => ("Crouching speed", "Скорость ползания"),
    InfiniteJumps => ("Infinite jumps", "Бесконечные прыжки"),
    DontTumble => ("Don't tumble", "Не падать"),
    DontTumbleHint => ("Disable tumbling from external sources", "Отключает падение от внешних источников"),

    Flashlight => ("FLASHLIGHT", "ФОНАРИК"),
    LightIntensity => ("Light intensity", "Яркость света"),
    IlluminationAngle => ("Illumination angle", "Угол освещения"),
    WorksWhileCrouching => ("Works while crouching", "Работает в приседе"),

    General => ("GENERAL", "ОБЩЕЕ"),
    Language => ("Language", "Язык"),
    MenuHotkey => ("Open / close menu", "Открыть / закрыть меню"),
    PressAnyKey => ("Press any key...", "Нажмите клавишу..."),

    Profile => ("PROFILE", "ПРОФИЛЬ"),
    ProfileName => ("Profile", "Профиль"),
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
    fn every_language_has_a_translation() {
        for lang in Language::ALL {
            assert!(!Text::TabPlayer.get(lang).is_empty());
            assert!(!Text::Failed.get(lang).is_empty());
        }
        assert_ne!(
            Text::Godmode.get(Language::English),
            Text::Godmode.get(Language::Russian)
        );
    }
}
