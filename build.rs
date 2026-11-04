//! Build script: embeds only the Chinese, Japanese and Korean glyphs that the translations use.
//!
//! The CJK font holds tens of thousands of glyphs (about 25 MB), while the menu needs a few hundred.
//! Every character of the translation sources that the interface font lacks is looked up in the CJK font, and a subset with just those glyphs and a Unicode `cmap` is written to `OUT_DIR/cjk_subset.ttf`, which `src/ui/mod.rs` embeds.
//! The build fails if a character has no glyph, so a translation can never show `?` for a missing glyph.

use std::collections::BTreeSet;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::{env, fs};

use allsorts::Font;
use allsorts::binary::read::ReadScope;
use allsorts::font::MatchingPresentation;
use allsorts::font_data::FontData;
use allsorts::subset::{CmapTarget, SubsetProfile, subset};

/// The full CJK font the subset is cut from.
const CJK_FONT: &str = "resources/fonts/sarasa_mono/SarasaMonoSlabSC-Regular.ttf";
/// Directory with one translation file per language.
const LANG_DIR: &str = "src/ui/lang";
/// Holds the native names of the languages, shown in the language selector.
const SETTINGS_FILE: &str = "src/settings.rs";
/// File name of the subset in `OUT_DIR`.
const SUBSET_FILE: &str = "cjk_subset.ttf";

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={CJK_FONT}");
    println!("cargo:rerun-if-changed={LANG_DIR}");
    println!("cargo:rerun-if-changed={SETTINGS_FILE}");

    let chars = wide_characters()?;
    let font_data = fs::read(CJK_FONT)?;
    let subset = subset_font(&font_data, &chars)?;
    fs::write(
        PathBuf::from(env::var("OUT_DIR")?).join(SUBSET_FILE),
        subset,
    )?;
    Ok(())
}

/// Whether the interface font has a glyph for `c`. Must match `in_base_font` in `src/ui/lang/mod.rs`.
fn in_base_font(c: char) -> bool {
    matches!(c, '\u{20}'..='\u{FF}' | '\u{400}'..='\u{52F}' | '\u{2DE0}'..='\u{2DFF}' | '\u{A640}'..='\u{A69F}')
}

/// Collects every character of the translation sources that the interface font lacks.
///
/// Whole files are scanned rather than only string literals: comments are English, so they add nothing, and a superset of the characters is harmless.
fn wide_characters() -> Result<BTreeSet<char>, Box<dyn Error>> {
    let mut files: Vec<PathBuf> = fs::read_dir(LANG_DIR)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    files.retain(|path| path.extension().is_some_and(|ext| ext == "rs"));
    files.push(Path::new(SETTINGS_FILE).to_path_buf());

    let mut chars = BTreeSet::new();
    for file in files {
        let text = fs::read_to_string(&file)?;
        chars.extend(
            text.chars()
                .filter(|&c| !c.is_whitespace() && !c.is_control() && !in_base_font(c)),
        );
    }
    Ok(chars)
}

/// Cuts `font_data` down to the glyphs of `chars`, keeping their `cmap` entries.
fn subset_font(font_data: &[u8], chars: &BTreeSet<char>) -> Result<Vec<u8>, Box<dyn Error>> {
    let scope = ReadScope::new(font_data);
    let file = scope.read::<FontData<'_>>()?;
    let mut font = Font::new(file.table_provider(0)?)?;

    let mut missing = String::new();
    // Glyph 0 is `.notdef`, which every font must keep first.
    let mut glyphs = BTreeSet::from([0u16]);
    for &c in chars {
        let (glyph, _) = font.lookup_glyph_index(c, MatchingPresentation::NotRequired, None);
        if glyph == 0 {
            missing.push(c);
        } else {
            glyphs.insert(glyph);
        }
    }
    if !missing.is_empty() {
        return Err(format!("{CJK_FONT} has no glyphs for: {missing}").into());
    }

    let glyphs: Vec<u16> = glyphs.into_iter().collect();
    Ok(subset(
        &file.table_provider(0)?,
        &glyphs,
        &SubsetProfile::Minimal,
        CmapTarget::Unicode,
    )?)
}
