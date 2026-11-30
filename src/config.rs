//! TOML storage for app preferences and cheat profiles.
//!
//! Files live next to the game executable (the process working directory):
//! - `repo_cheat_menu.toml` holds [`AppSettings`];
//! - `configs/<name>.toml` holds one [`CheatSettings`] profile each. The profile named `default` is loaded on startup.
//!
//! A profile looks like this; missing keys take default values:
//!
//! ```toml
//! [health]
//! godmode = true
//!
//! [movement]
//! walk_mult = 2
//!
//! [flashlight]
//! angle = 90
//! ```

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::settings::{self, AimPriority, AppSettings, CheatSettings};

/// Global preferences file.
const APP_FILE: &str = "repo_cheat_menu.toml";
/// Directory with profile files.
const PROFILES_DIR: &str = "configs";
/// Extension of profile files.
const PROFILE_EXT: &str = "toml";
/// Profile loaded automatically on startup.
pub(crate) const DEFAULT_PROFILE: &str = "default";
/// Longest accepted profile name, in characters.
const MAX_PROFILE_NAME: usize = 63;

/// Error of a configuration file operation.
#[derive(Debug)]
pub(crate) enum ConfigError {
    /// The profile name is not accepted by [`is_valid_profile_name`].
    InvalidName,
    /// The file cannot be read or written.
    Io(io::Error),
    /// The file is not valid TOML or has values of the wrong type.
    Parse(toml::de::Error),
    /// The settings cannot be encoded as TOML.
    Serialize(toml::ser::Error),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName => write!(f, "invalid profile name"),
            Self::Io(e) => write!(f, "{e}"),
            Self::Parse(e) => write!(f, "invalid TOML: {}", e.message()),
            Self::Serialize(e) => write!(f, "cannot encode TOML: {e}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidName => None,
            Self::Io(e) => Some(e),
            Self::Parse(e) => Some(e),
            Self::Serialize(e) => Some(e),
        }
    }
}

impl From<io::Error> for ConfigError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<toml::de::Error> for ConfigError {
    fn from(e: toml::de::Error) -> Self {
        Self::Parse(e)
    }
}

impl From<toml::ser::Error> for ConfigError {
    fn from(e: toml::ser::Error) -> Self {
        Self::Serialize(e)
    }
}

/// Returns `true` if `name` can be used as a profile file name: 1..=63 characters of letters, digits, spaces, `-` and `_`.
///
/// This also rules out path separators and `..`, so a profile can never escape the profiles directory.
pub(crate) fn is_valid_profile_name(name: &str) -> bool {
    let len = name.chars().count();
    (1..=MAX_PROFILE_NAME).contains(&len)
        && name.trim() == name
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
}

fn profile_path(name: &str) -> Result<PathBuf, ConfigError> {
    if !is_valid_profile_name(name) {
        return Err(ConfigError::InvalidName);
    }
    Ok(PathBuf::from(PROFILES_DIR).join(format!("{name}.{PROFILE_EXT}")))
}

/// The parts of a profile file that are not in [`CheatSettings`].
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct ProfileExtras {
    /// The aimbot's custom target order, written as `[[aimbot_targets]]` tables at the end of the file.
    #[serde(default)]
    aimbot_targets: Vec<AimPriority>,
}

/// Parses a profile and clamps its values to the valid ranges.
fn parse_profile(text: &str) -> Result<CheatSettings, ConfigError> {
    Ok(toml::from_str::<CheatSettings>(text)?.clamped())
}

/// Parses the custom aimbot targets of a profile; unknown keys are ignored, so it reads its own part of the same file as [`parse_profile`].
fn parse_aim_targets(text: &str) -> Result<Vec<AimPriority>, ConfigError> {
    Ok(toml::from_str::<ProfileExtras>(text)?.aimbot_targets)
}

/// Encodes a profile: the settings tables, then the custom aimbot targets, if any.
///
/// The targets go last because an array of tables cannot be followed by the plain keys of the settings.
fn encode_profile(cheat: &CheatSettings, targets: &[AimPriority]) -> Result<String, ConfigError> {
    let mut text = toml::to_string(cheat)?;
    if !targets.is_empty() {
        let extras = ProfileExtras {
            aimbot_targets: targets.to_vec(),
        };
        text.push('\n');
        text.push_str(&toml::to_string(&extras)?);
    }
    Ok(text)
}

/// Parses app preferences and replaces invalid values with defaults.
fn parse_app(text: &str) -> Result<AppSettings, ConfigError> {
    Ok(toml::from_str::<AppSettings>(text)?.validated())
}

/// Loads [`AppSettings`] from the global file into the shared state. A missing file keeps the defaults.
///
/// # Errors
///
/// Returns [`ConfigError`] if the file exists but cannot be read or parsed.
pub(crate) fn load_app() -> Result<(), ConfigError> {
    let text = match fs::read_to_string(APP_FILE) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    settings::set_app(parse_app(&text)?);
    Ok(())
}

/// Saves the current [`AppSettings`] to the global file.
///
/// # Errors
///
/// Returns [`ConfigError`] if the settings cannot be encoded or the file cannot be written.
pub(crate) fn save_app() -> Result<(), ConfigError> {
    fs::write(APP_FILE, toml::to_string(&settings::app())?)?;
    Ok(())
}

/// Saves the current [`CheatSettings`] as profile `name`.
///
/// # Errors
///
/// Returns [`ConfigError::InvalidName`] for an invalid name, or another [`ConfigError`] if the file cannot be written.
pub(crate) fn save_profile(name: &str) -> Result<(), ConfigError> {
    let path = profile_path(name)?;
    let text = encode_profile(&settings::cheat(), &settings::aim_priority())?;
    fs::create_dir_all(PROFILES_DIR)?;
    fs::write(path, text)?;
    Ok(())
}

/// Loads profile `name` into the shared state.
///
/// # Errors
///
/// Returns [`ConfigError::InvalidName`] for an invalid name, or another [`ConfigError`] if the file cannot be read or parsed. The current settings are kept on error.
pub(crate) fn load_profile(name: &str) -> Result<(), ConfigError> {
    let text = fs::read_to_string(profile_path(name)?)?;
    let cheat = parse_profile(&text)?;
    let targets = parse_aim_targets(&text)?;
    settings::set_cheat(cheat);
    settings::set_aim_priority(targets);
    Ok(())
}

/// Deletes profile `name`.
///
/// # Errors
///
/// Returns [`ConfigError::InvalidName`] for an invalid name, or [`ConfigError::Io`] if the file cannot be removed.
pub(crate) fn delete_profile(name: &str) -> Result<(), ConfigError> {
    fs::remove_file(profile_path(name)?)?;
    Ok(())
}

/// Files written by [`create_missing_defaults`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CreatedDefaults {
    pub(crate) app: bool,
    pub(crate) profile: bool,
}

/// Creates `repo_cheat_menu.toml` and `configs/default.toml` with default values if they do not exist yet, so users can find and edit them.
///
/// Existing files are never overwritten.
///
/// # Errors
///
/// Returns [`ConfigError`] if a file cannot be created or written.
pub(crate) fn create_missing_defaults() -> Result<CreatedDefaults, ConfigError> {
    let app = write_if_missing(PathBuf::from(APP_FILE).as_path(), || {
        toml::to_string(&AppSettings::DEFAULT)
    })?;
    fs::create_dir_all(PROFILES_DIR)?;
    let profile = write_if_missing(profile_path(DEFAULT_PROFILE)?.as_path(), || {
        toml::to_string(&CheatSettings::DEFAULT)
    })?;
    Ok(CreatedDefaults { app, profile })
}

/// Writes the text produced by `content` to `path` unless the file already exists. Returns `true` if the file was created.
///
/// The file is opened with `create_new`, so an existing file is never truncated, even if it appears between the check and the write.
fn write_if_missing(
    path: &Path,
    content: impl FnOnce() -> Result<String, toml::ser::Error>,
) -> Result<bool, ConfigError> {
    let mut file = match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    file.write_all(content()?.as_bytes())?;
    Ok(true)
}

/// Returns `true` if profile `name` exists.
pub(crate) fn profile_exists(name: &str) -> bool {
    profile_path(name).is_ok_and(|path| path.is_file())
}

/// Lists saved profiles, sorted by name. A missing directory yields an empty list.
pub(crate) fn list_profiles() -> Vec<String> {
    let Ok(entries) = fs::read_dir(PROFILES_DIR) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|entry| {
            let path = entry.path();
            let has_ext = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(PROFILE_EXT));
            let stem = path.file_stem()?.to_str()?.to_owned();
            (has_ext && is_valid_profile_name(&stem)).then_some(stem)
        })
        .collect();
    names.sort_unstable();
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{DEFAULT_MENU_KEY, Language};

    /// A fresh empty directory under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("repo_cheat_menu_{name}_{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp dir is writable");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn write_if_missing_creates_file_once() {
        let dir = TempDir::new("create_once");
        let path = dir.0.join("app.toml");

        let created = write_if_missing(&path, || toml::to_string(&AppSettings::DEFAULT))
            .expect("file can be created");
        assert!(created);
        let text = fs::read_to_string(&path).expect("file exists");
        assert_eq!(
            parse_app(&text).expect("defaults parse"),
            AppSettings::DEFAULT
        );

        let created = write_if_missing(&path, || {
            unreachable!("content is not built for an existing file")
        })
        .expect("existing file is not an error");
        assert!(!created);
    }

    #[test]
    fn write_if_missing_keeps_existing_content() {
        let dir = TempDir::new("keep_existing");
        let path = dir.0.join("default.toml");
        fs::write(&path, "[health]\ngodmode = true\n").expect("file can be written");

        let created = write_if_missing(&path, || toml::to_string(&CheatSettings::DEFAULT))
            .expect("existing file is not an error");
        assert!(!created);
        let profile = parse_profile(&fs::read_to_string(&path).expect("file exists"))
            .expect("profile parses");
        assert!(profile.health.godmode);
    }

    #[test]
    fn default_profile_file_round_trips() {
        let text = toml::to_string(&CheatSettings::DEFAULT).expect("defaults encode");
        assert_eq!(
            parse_profile(&text).expect("defaults parse"),
            CheatSettings::DEFAULT
        );
    }

    #[test]
    fn profile_round_trips_through_toml() {
        let mut original = CheatSettings::DEFAULT;
        original.health.godmode = true;
        original.movement.walk_mult = 3;
        original.flashlight.angle = 90;
        original.flashlight.allow_in_crouch = true;

        let text = toml::to_string(&original).expect("settings always encode");
        assert!(text.contains("[health]"));
        assert_eq!(parse_profile(&text).expect("encoded text parses"), original);
    }

    #[test]
    fn aim_targets_round_trip_after_the_settings() {
        let mut cheat = CheatSettings::DEFAULT;
        cheat.aimbot.enabled = true;
        cheat.cosmetics.esp_mode = settings::EspMode::Text;
        let targets = vec![
            AimPriority {
                name: "Huntsman".to_owned(),
                enabled: true,
            },
            AimPriority {
                name: "Robe".to_owned(),
                enabled: false,
            },
        ];
        let text = encode_profile(&cheat, &targets).expect("profile encodes");
        assert_eq!(parse_profile(&text).expect("settings parse"), cheat);
        assert_eq!(parse_aim_targets(&text).expect("targets parse"), targets);

        let plain = encode_profile(&cheat, &[]).expect("profile encodes");
        assert!(!plain.contains("aimbot_targets"));
        assert!(parse_aim_targets(&plain).expect("targets parse").is_empty());
        let missing_flag = "[[aimbot_targets]]\nname = \"Duck\"\n";
        assert!(parse_aim_targets(missing_flag).expect("targets parse")[0].enabled);
    }

    #[test]
    fn missing_keys_take_defaults() {
        let parsed = parse_profile("[movement]\nwalk_mult = 2\n").expect("valid TOML");
        let mut expected = CheatSettings::DEFAULT;
        expected.movement.walk_mult = 2;
        assert_eq!(parsed, expected);
        assert_eq!(
            parse_profile("").expect("empty file is valid"),
            CheatSettings::DEFAULT
        );
    }

    #[test]
    fn profiles_with_old_esp_flags_still_load() {
        let old = "[enemies]\nesp = true\nno_grab_max_time = true\n\n[players]\nesp = true\nchams = true\n\n[valuables]\nesp = true\nchams = true\nesp_distance = 80\n\n[cosmetics]\nboxes_esp = true\nremove_limit = true\n";
        let profile = parse_profile(old).expect("old boolean ESP keys are ignored");
        assert!(profile.enemies.no_grab_max_time);
        assert_eq!(profile.valuables.esp_distance, 80);
        assert_eq!(profile.players.esp_mode, crate::settings::EspMode::Off);
        assert!(profile.cosmetics.remove_limit);
        assert_eq!(profile.cosmetics.esp_mode, crate::settings::EspMode::Off);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let parsed = parse_profile(
            "[health]\ngodmode = true\nremoved_feature = 1\n\n[esp]\nenemies = true\n",
        )
        .expect("unknown keys are allowed");
        assert!(parsed.health.godmode);
    }

    #[test]
    fn wrong_types_are_rejected() {
        assert!(matches!(
            parse_profile("[health]\ngodmode = \"maybe\"\n"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn parsed_values_are_clamped() {
        let parsed = parse_profile("[movement]\nsprint_mult = 50\n[flashlight]\nintensity = 0\n")
            .expect("valid TOML");
        assert_eq!(parsed.movement.sprint_mult, 5);
        assert_eq!(parsed.flashlight.intensity, 10);
    }

    #[test]
    fn app_settings_parse_and_validate() {
        // 4288 = 0x10C0: a valid key code with an unknown modifier flag.
        let app = parse_app("menu_key = 4288\nlanguage = \"russian\"\n").expect("valid TOML");
        assert_eq!(app.menu_key, DEFAULT_MENU_KEY);
        assert_eq!(app.language, Language::Russian);
        assert!(parse_app("language = \"klingon\"\n").is_err());
    }

    #[test]
    fn menu_window_round_trips_and_is_optional() {
        let mut app = AppSettings::DEFAULT;
        let plain = toml::to_string(&app).expect("defaults encode");
        assert!(!plain.contains("menu_window"));
        assert_eq!(parse_app(&plain).expect("defaults parse").menu_window, None);

        app.menu_window = Some(settings::WindowLayout {
            x: 120.0,
            y: 40.0,
            width: 900.0,
            height: 640.0,
        });
        let text = toml::to_string(&app).expect("layout encodes");
        assert_eq!(
            parse_app(&text).expect("layout parses").menu_window,
            app.menu_window
        );

        let broken = "[menu_window]\nx = 0.0\ny = 0.0\nwidth = 10.0\nheight = 10.0\n";
        assert_eq!(parse_app(broken).expect("valid TOML").menu_window, None);
    }

    #[test]
    fn profile_names_cannot_escape_directory() {
        assert!(is_valid_profile_name("default"));
        assert!(is_valid_profile_name("My profile_2"));
        assert!(is_valid_profile_name("Профиль"));
        assert!(!is_valid_profile_name(""));
        assert!(!is_valid_profile_name("../evil"));
        assert!(!is_valid_profile_name("a\\b"));
        assert!(!is_valid_profile_name(" padded "));
        assert!(!is_valid_profile_name(&"x".repeat(64)));
    }
}
