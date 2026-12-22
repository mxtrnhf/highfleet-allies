//! Shared read-only Modloader input validation. No hooks or game-memory access.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::overlay::load_overlay;
use crate::vanilla_keys;

/// A Tarkhan that passed on-disk preflight, not a registered NPC.
pub struct Candidate {
    pub pack: String,
    pub id: String,
    pub flagship: String,
    pub greeting: String,
}

/// Discover `Modloader/events/<pack>/build` and validate installed Tarkhan pack inputs.
pub fn candidates(game: &Path) -> Result<Vec<Candidate>, String> {
    let packs = game.join("Modloader/events");
    let directories = match fs::read_dir(&packs) {
        Ok(directories) => directories,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(format!("{}: {err}", packs.display())),
    };
    let mut builds = Vec::new();
    for directory in directories {
        let directory = directory.map_err(|err| format!("{}: {err}", packs.display()))?;
        if !directory
            .file_type()
            .map_err(|err| err.to_string())?
            .is_dir()
        {
            continue;
        }
        let build = directory.path().join("build");
        if build
            .join("events.json")
            .try_exists()
            .map_err(|err| format!("{}: {err}", build.display()))?
        {
            builds.push(build);
        }
    }
    builds.sort();

    let mut overlays = Vec::new();
    for build in builds {
        let overlay = load_overlay(&build).map_err(|err| format!("{}: {err}", build.display()))?;
        if !overlay.tarkhans.is_empty() {
            overlays.push(overlay);
        }
    }
    if overlays.is_empty() {
        return Ok(Vec::new());
    }

    let mut keys = BTreeMap::new();
    for (language, filename) in [("en", "english.seria_enc"), ("ru", "russian.seria_enc")] {
        keys.insert(
            language,
            vanilla_keys(&game.join("Data/Dialogs").join(filename), language)?,
        );
    }
    let mut candidates = Vec::new();
    for overlay in overlays {
        for (language, records) in &overlay.records {
            let known = keys
                .get_mut(language.as_str())
                .ok_or("unsupported Tarkhan language")?;
            for record in records {
                let delimiter = record
                    .iter()
                    .position(|&byte| byte == b'\t')
                    .ok_or("missing key delimiter")?;
                let key =
                    std::str::from_utf8(&record[..delimiter]).map_err(|err| err.to_string())?;
                if !known.insert(key.to_owned()) {
                    return Err(format!("{}: {language} dialogue key `{key}` collides with stock or another Tarkhan pack", overlay.pack));
                }
            }
        }
        for tarkhan in overlay.tarkhans {
            let design = game
                .join("Objects/Designs")
                .join(format!("{}.seria", tarkhan.flagship));
            let metadata = fs::metadata(&design)
                .map_err(|err| format!("{}: {}: {err}", tarkhan.id, design.display()))?;
            if !metadata.is_file() {
                return Err(format!(
                    "{}: {} is not a design file",
                    tarkhan.id,
                    design.display()
                ));
            }
            candidates.push(Candidate {
                pack: overlay.pack.clone(),
                id: tarkhan.id,
                flagship: tarkhan.flagship,
                greeting: tarkhan.greeting_key,
            });
        }
    }
    Ok(candidates)
}
