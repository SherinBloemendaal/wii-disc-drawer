//! Console and game regions.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

/// The region of a Wii console, or the region a game is locked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Region {
    /// Europe and Australia.
    Pal,
    /// North and South America.
    NtscU,
    /// Japan and Taiwan.
    NtscJ,
    /// South Korea.
    Korea,
}

impl Region {
    /// All regions, in the order the app lists them.
    pub const ALL: [Region; 4] = [Region::Pal, Region::NtscU, Region::NtscJ, Region::Korea];

    /// Short, user-facing name.
    pub fn label(self) -> &'static str {
        match self {
            Region::Pal => "PAL",
            Region::NtscU => "NTSC-U",
            Region::NtscJ => "NTSC-J",
            Region::Korea => "Korea",
        }
    }

    /// Region from the region code a Wii disc stores at offset 0x4E000.
    ///
    /// Codes: 0 Japan, 1 America, 2 Europe, 4 Korea. Code 3 is used by region-free homebrew
    /// discs and gives `None`, as do unknown codes.
    pub fn from_wii_region_code(code: u32) -> Option<Region> {
        match code {
            0 => Some(Region::NtscJ),
            1 => Some(Region::NtscU),
            2 => Some(Region::Pal),
            4 => Some(Region::Korea),
            _ => None,
        }
    }

    /// Region guessed from the fourth character of a game ID.
    ///
    /// Used for GameCube discs, which have no region block, and as a fallback.
    pub fn from_game_id(id: &str) -> Option<Region> {
        match id.as_bytes().get(3)? {
            b'E' | b'N' => Some(Region::NtscU),
            b'J' | b'W' => Some(Region::NtscJ),
            b'K' | b'Q' | b'T' => Some(Region::Korea),
            b'P' | b'D' | b'F' | b'H' | b'I' | b'L' | b'M' | b'R' | b'S' | b'U' | b'V' | b'X'
            | b'Y' | b'Z' => Some(Region::Pal),
            _ => None,
        }
    }
}

impl fmt::Display for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Error for a region name that is not recognised.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown region \"{0}\": use pal, ntsc-u, ntsc-j or korea")]
pub struct ParseRegionError(String);

impl FromStr for Region {
    type Err = ParseRegionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "pal" | "eur" | "europe" => Ok(Region::Pal),
            "ntsc-u" | "ntscu" | "usa" | "us" => Ok(Region::NtscU),
            "ntsc-j" | "ntscj" | "jpn" | "japan" => Ok(Region::NtscJ),
            "korea" | "kor" | "ntsc-k" => Ok(Region::Korea),
            _ => Err(ParseRegionError(s.to_string())),
        }
    }
}

/// Whether a game plays on a console without a region patch.
///
/// A game without a known region (region-free homebrew) plays everywhere.
pub fn plays_on(console: Region, game: Option<Region>) -> bool {
    match game {
        None => true,
        Some(game) => game == console,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wii_region_codes() {
        assert_eq!(Region::from_wii_region_code(0), Some(Region::NtscJ));
        assert_eq!(Region::from_wii_region_code(1), Some(Region::NtscU));
        assert_eq!(Region::from_wii_region_code(2), Some(Region::Pal));
        assert_eq!(Region::from_wii_region_code(3), None);
        assert_eq!(Region::from_wii_region_code(4), Some(Region::Korea));
        assert_eq!(Region::from_wii_region_code(99), None);
    }

    #[test]
    fn game_id_regions() {
        assert_eq!(Region::from_game_id("RMGP01"), Some(Region::Pal));
        assert_eq!(Region::from_game_id("SB4E01"), Some(Region::NtscU));
        assert_eq!(Region::from_game_id("RMGJ01"), Some(Region::NtscJ));
        assert_eq!(Region::from_game_id("RMGK01"), Some(Region::Korea));
        assert_eq!(Region::from_game_id("RMG"), None);
    }

    #[test]
    fn parse_and_display_round_trip() {
        for region in Region::ALL {
            assert_eq!(region.label().parse::<Region>(), Ok(region));
        }
        assert!("mars".parse::<Region>().is_err());
    }

    #[test]
    fn region_lock() {
        assert!(plays_on(Region::Pal, Some(Region::Pal)));
        assert!(!plays_on(Region::Pal, Some(Region::NtscU)));
        assert!(plays_on(Region::Pal, None));
    }
}
