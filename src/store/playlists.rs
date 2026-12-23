//! The index is the publication point for membership, order and cursors.
//! Never scan a directory to reconstruct a library or adopt unowned files.
use super::*;
use anyhow::ensure;
use serde_json::ser::CompactFormatter;
use tempfile::NamedTempFile;

const VERSION: u8 = 2;

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(super) struct Saved {
    name: String,
    file: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Index {
    format: u8,
    active: String,
    liked: String,
    files: Vec<Row>,
    #[serde(skip_serializing)]
    lists: Vec<Playlist>, // legacy inline playlists
}

#[derive(Serialize, Deserialize)]
struct Row {
    id: String,
    file: String,
    pos: usize,
}

#[derive(Serialize)]
struct Contents<'a> {
    id: &'a str,
    name: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    source: &'a str,
    tracks: &'a [Value],
    #[serde(skip_serializing_if = "Option::is_none")]
    original_order: Option<&'a [usize]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mix_version: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mix_pending: Option<bool>,
}

fn check_order(list: &Playlist) -> Result<()> {
    if let Some(order) = &list.original_order {
        let n = list.tracks.len();
        ensure!(n >= 2 && order.len() == n, "Invalid mix length");
        let mut seen = vec![false; n];
        for &slot in order.iter() {
            ensure!(slot < n && !seen[slot], "Invalid mix order");
            seen[slot] = true;
        }
    }
    Ok(())
}

fn folder(index: &Path) -> PathBuf {
    index.with_file_name("Playlists")
}

fn check_path(path: &Path, directory: bool) -> Result<()> {
    let m = fs::symlink_metadata(path).with_context(|| path.display().to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(m.file_attributes() & 0x400 == 0, "Redirected playlist path");
    }
    ensure!(
        if directory { m.is_dir() } else { m.is_file() },
        "Invalid playlist path"
    );
    Ok(())
}

fn stem(title: &str) -> String {
    let value: String = title
        .chars()
        .take(60)
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let value = value.trim().trim_end_matches([' ', '.']);
    let device = value
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if value.is_empty() {
        "Playlist".into()
    } else if matches!(
        device.as_str(),
        "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        device
            .strip_prefix(prefix)
            .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
    }) {
        format!("_{value}")
    } else {
        value.to_owned()
    }
}

fn valid_name(file: &str, name: &str) -> bool {
    let base = stem(name);
    file.strip_suffix(".json").is_some_and(|s| {
        s == base
            || s.strip_prefix(&base)
                .and_then(|s| s.strip_prefix(" ("))
                .and_then(|s| s.strip_suffix(')'))
                .is_some_and(|s| s.parse::<u32>().is_ok())
    })
}

pub(super) fn load(path: &Path) -> Result<Library> {
    let dir = folder(path);
    let index: Index = if dir.try_exists()? {
        // Never let a damaged/missing index reinitialize a split library.
        check_path(&dir, true)?;
        check_path(path, false)?;
        serde_json::from_slice(&fs::read(path)?)?
    } else {
        load_config(path)?
    };
    let mut lib = Library {
        active: index.active,
        liked: index.liked,
        ..Default::default()
    };
    let mut ids = HashSet::new();
    if index.format == 0 && index.files.is_empty() {
        ensure!(
            !index.lists.is_empty() || !dir.try_exists()?,
            "Empty playlist index"
        );
        for list in index.lists {
            check_order(&list)?;
            ensure!(
                !list.id.is_empty() && ids.insert(list.id.clone()),
                "Invalid legacy playlist ID"
            );
            lib.lists.push(list);
        }
        return Ok(lib);
    }
    ensure!(
        index.format == VERSION && index.lists.is_empty() && !index.files.is_empty(),
        "Invalid playlist index"
    );
    let mut names = HashSet::new();
    for row in index.files {
        ensure!(
            !row.id.is_empty() && ids.insert(row.id.clone()),
            "Duplicate playlist ID"
        );
        ensure!(
            row.file.ends_with(".json")
                && !row.file.contains(['/', '\\', ':', '\0'])
                && names.insert(row.file.to_lowercase()),
            "Invalid playlist filename"
        );
        let file = dir.join(&row.file);
        check_path(&file, false)?;
        let mut list: Playlist =
            serde_json::from_slice(&fs::read(&file)?).with_context(|| row.file.clone())?;
        check_order(&list).with_context(|| row.file.clone())?;
        ensure!(
            list.id == row.id && valid_name(&row.file, &list.name),
            "Playlist mismatch: {}",
            row.file
        );
        list.pos = row.pos;
        lib.files.insert(
            row.id,
            Saved {
                name: list.name.clone(),
                file: row.file,
            },
        );
        lib.lists.push(list);
    }
    Ok(lib)
}

pub(super) struct Pending {
    index: NamedTempFile,
    writes: Vec<(NamedTempFile, String, bool)>,
    files: HashMap<String, Saved>,
}

pub(super) fn prepare(lib: &Library, path: &Path) -> Result<Pending> {
    let dir = folder(path);
    if path.try_exists()? {
        check_path(path, false)?;
    }
    if lib.files.is_empty() && !dir.try_exists()? {
        fs::create_dir(&dir)?;
    }
    check_path(&dir, true)?;
    let mut index = Index {
        format: VERSION,
        active: lib.active.clone(),
        liked: lib.liked.clone(),
        ..Default::default()
    };
    let mut used: HashSet<_> = lib.files.values().map(|s| s.file.to_lowercase()).collect();
    let mut files = HashMap::new();
    let mut writes = Vec::new();
    for p in &lib.lists {
        let previous = lib.files.get(&p.id).filter(|s| s.name == p.name);
        let file = if let Some(old) = previous {
            old.file.clone()
        } else {
            let base = stem(&p.name);
            let mut file = format!("{base}.json");
            let mut suffix = 2;
            while used.contains(&file.to_lowercase()) || dir.join(&file).try_exists()? {
                file = format!("{base} ({suffix}).json");
                suffix += 1;
            }
            used.insert(file.to_lowercase());
            file
        };
        if previous.is_none() || lib.changed.contains(&p.id) {
            let data = Contents {
                id: &p.id,
                name: &p.name,
                source: &p.source,
                tracks: &p.tracks,
                original_order: p.original_order.as_deref().map(Vec::as_slice),
                mix_version: p.smart_mix().then_some(p.mix_version),
                mix_pending: (p.smart_mix() && p.mix_pending).then_some(true),
            };
            let temp = prepare_json(&dir.join(&file), &data, CompactFormatter)?;
            // The very first index replaces the original monolithic library.
            if lib.files.is_empty() {
                temp.as_file().sync_all()?;
            }
            writes.push((temp, file.clone(), previous.is_some()));
        }
        index.files.push(Row {
            id: p.id.clone(),
            file: file.clone(),
            pos: p.pos,
        });
        files.insert(
            p.id.clone(),
            Saved {
                name: p.name.clone(),
                file,
            },
        );
    }
    Ok(Pending {
        index: prepare_json(path, &index, CompactFormatter)?,
        writes,
        files,
    })
}

impl Pending {
    pub(super) fn commit(self, lib: &mut Library) -> Result<()> {
        let path = lib.path.as_ref().unwrap();
        let dir = folder(path);
        check_path(&dir, true)?;
        // Publish only after the engine has rechecked the snapshot revision.
        // New names cannot replace unrelated files, even in a creation race.
        for (temp, file, replace) in self.writes {
            let target = dir.join(file);
            if replace {
                check_path(&target, false)?;
                temp.persist(target)?;
            } else {
                temp.persist_noclobber(target)?;
            }
        }
        self.index.persist(path)?;
        for (id, old) in &lib.files {
            if self.files.get(id).is_none_or(|s| s.file != old.file) {
                let file = dir.join(&old.file);
                if check_path(&file, false).is_ok()
                    && let Err(err) = fs::remove_file(file)
                {
                    crate::log(format!("Playlist cleanup: {err}"));
                }
            }
        }
        lib.files = self.files;
        Ok(())
    }
}
