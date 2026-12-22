use super::*;
use tempfile::tempdir;

fn check_migration(source: &[u8]) -> Result<()> {
    let temp = tempdir()?;
    let path = temp.path().join("playlists.json");
    let before: Index = serde_json::from_slice(source)?;
    ensure!(before.format == 0 && !before.lists.is_empty());
    fs::write(&path, source)?;
    let lib = Library::load(temp.path());
    ensure!(lib.save_error().is_none());
    let saved = fs::read(&path)?;
    let index: Index = serde_json::from_slice(&saved)?;
    ensure!(index.format == VERSION && index.files.len() == before.lists.len());
    let mut loaded = Library::load(temp.path());
    ensure!(loaded.save_error().is_none());
    ensure!(loaded.active == before.active && loaded.liked == before.liked);
    ensure!(loaded.lists.len() == before.lists.len());
    for (old, new) in before.lists.iter().zip(&loaded.lists) {
        ensure!(old.id == new.id && old.name == new.name && old.source == new.source);
        ensure!(old.tracks == new.tracks && old.pos == new.pos);
    }
    let active = loaded.active.clone();
    loaded.set_pos(&active, 17);
    let write = prepare(&loaded, &path)?;
    assert!(write.writes.is_empty());
    loaded.flush_on_exit();
    assert_eq!(Library::load(temp.path()).get(&active).unwrap().pos, 17);
    eprintln!(
        "{} playlists, {} tracks, {} bytes -> {} bytes per position snapshot",
        loaded.lists.len(),
        loaded.lists.iter().map(|p| p.tracks.len()).sum::<usize>(),
        source.len(),
        saved.len()
    );
    Ok(())
}

#[test]
fn legacy_names_tracks_origins_and_positions_survive_two_restarts() -> Result<()> {
    let old = json!({"active":"7","liked":"2","lists":[
        {"id":"2","name":"Джем / утро","pos":1,"tracks":[{"url":"a","custom":77}]},
        {"id":"7","name":"джем / утро","source":"source","pos":3,"tracks":[{"url":"b","mix_bpm":126}]},
        {"id":"live-22","name":"NUL","tracks":[]}
    ]});
    check_migration(&serde_json::to_vec(&old)?)?;
    assert_eq!(stem("NUL"), "_NUL");
    assert_eq!(stem("com1.ext"), "_com1.ext");
    assert_eq!(stem("../A:B? "), ".._A_B_");
    Ok(())
}

#[test]
#[ignore = "Optional read-only migration test on a local legacy library"]
fn migrate_private_library_in_an_isolated_directory() -> Result<()> {
    if let Some(path) = std::env::var_os("LUMA_TEST_LEGACY_LIBRARY") {
        check_migration(&fs::read(path)?)?;
    }
    Ok(())
}

#[test]
fn edit_one_file_and_retire_only_the_owned_name() -> Result<()> {
    let temp = tempdir()?;
    let mut lib = Library::load(temp.path());
    let p = lib.active.clone();
    let dir = temp.path().join("Playlists");
    let other = dir.join("Тест.json");
    fs::write(&other, b"other")?;
    let id = lib.create("Тест", false, "");
    assert!(dir.join("Тест (2).json").is_file());
    let second = lib.create("ТЕСТ", false, "");
    assert!(dir.join("ТЕСТ (3).json").is_file());
    lib.add(&id, vec![json!({"url":"a"})]);
    lib.set_pos(&p, 1);
    lib.update_tracks(&id, vec![(0, "a".to_owned(), json!({"title":"song"}))]);
    let batch = prepare(&lib, lib.path.as_ref().unwrap())?;
    assert_eq!(batch.writes.len(), 1);
    assert_eq!(batch.writes[0].1, "Тест (2).json");
    lib.publish(Ok(batch));
    lib.rename(&id, "Подборка");
    assert!(!dir.join("Тест (2).json").exists());
    assert!(dir.join("Подборка.json").is_file());
    lib.delete(&second);
    assert!(!dir.join("ТЕСТ (3).json").exists());
    let loaded = Library::load(temp.path());
    assert_eq!(loaded.get(&id).unwrap().tracks[0]["title"], "song");
    assert_eq!(fs::read(other)?, b"other");
    Ok(())
}

#[test]
fn failed_migration_preserves_the_original_and_missing_tracks_block_writes() -> Result<()> {
    let temp = tempdir()?;
    let index = temp.path().join("playlists.json");
    let dir = folder(&index);
    let old = br#"{"active":"1","lists":[{"id":"1","name":"old","tracks":[{"url":"a"}]}]}"#;
    fs::write(&index, old)?;
    fs::write(&dir, b"occupied")?;
    let bad = Library::load(temp.path());
    assert!(bad.save_error().is_some());
    assert_eq!(fs::read(&index)?, old);
    fs::remove_file(&dir)?;
    let good = Library::load(temp.path());
    assert!(good.save_error().is_none());
    let saved = fs::read(&index)?;
    fs::remove_file(dir.join("old.json"))?;
    let mut bad = Library::load(temp.path());
    assert!(bad.save_error().is_some() && !bad.can_retry());
    bad.create("ignored", true, "");
    bad.flush_on_exit();
    assert_eq!(fs::read(index)?, saved);
    Ok(())
}

#[test]
fn path_escape_in_a_damaged_index_cannot_adopt_an_external_file() -> Result<()> {
    let temp = tempdir()?;
    let index = temp.path().join("playlists.json");
    fs::create_dir(folder(&index))?;
    for name in [
        "../bad.json",
        r"..\bad.json",
        "X:bad.json",
        "f.json:other.json",
    ] {
        write_json(
            &index,
            &json!({"format":VERSION,"files":[{"id":"1","file":name,"pos":0}]}),
        )?;
        assert!(Library::load(temp.path()).save_error().is_some());
    }
    Ok(())
}
