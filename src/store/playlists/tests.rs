use super::*;
use tempfile::tempdir;

#[test]
fn mix_survives_restart_and_restores_edits_and_cursor_in_place() -> Result<()> {
    let temp = tempdir()?;
    let mut lib = Library::load(temp.path());
    let pid = lib.active.clone();
    let row = |id: usize| json!({"url": format!("https://example.test/{id}"),"title": id});
    let original = (0..5).map(row).collect::<Vec<_>>();
    lib.add(&pid, original.clone());
    let order = vec![0, 3, 1, 4, 2];
    let mixed = order.iter().copied().map(row).collect();
    lib.apply_mix(&pid, mixed, order, "https://example.test/1", false);
    lib.flush_on_exit();
    let mut lib = Library::load(temp.path());
    let playlist = lib.get(&pid).unwrap();
    assert_eq!(playlist.pos, 3);
    assert_eq!(lib.peek().unwrap().0.tracks[3]["title"], 4);
    let api = json!(playlist);
    assert_eq!(api["smart_mix"], true);
    assert!(api.get("original_order").is_none());
    lib.remove(&pid, "https://example.test/3");
    lib.add(&pid, vec![row(5), row(2)]);
    lib.update_tracks(
        &pid,
        vec![(2, "https://example.test/4".into(), json!({"duration":123}))],
    );
    lib.restore_order(&pid, "https://example.test/1");
    lib.flush_on_exit();
    let lib = Library::load(temp.path());
    assert_eq!(lib.lists.len(), 1);
    let p = lib.get(&pid).unwrap();
    assert!(json!(p).get("smart_mix").is_none());
    assert_eq!(p.pos, 2);
    assert!(
        p.tracks
            .iter()
            .zip([0, 1, 2, 4, 5])
            .all(|(item, id)| item["title"] == id)
    );
    assert_eq!(p.tracks[3]["duration"], 123);
    Ok(())
}

#[test]
fn invalid_mix_order_is_rejected_before_it_can_overwrite_a_playlist() {
    for order in [vec![0], vec![1, 1], vec![0, 2]] {
        let playlist: Playlist = serde_json::from_value(json!({
            "id":"a", "name":"A", "tracks":[{},{}], "original_order":order
        }))
        .unwrap();
        assert!(check_order(&playlist).is_err());
    }
}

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
#[cfg(windows)]
fn locked_index_keeps_previous_mix_and_cursor_until_retry() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = tempdir()?;
    let path = temp.path().join("playlists.json");
    let dir = folder(&path);
    let mut lib = Library::load(temp.path());
    let pid = lib.active.clone();
    lib.rename(&pid, "Вечер");
    let song = |id: &str| json!({"url": format!("https://example.test/{id}"),"title": id});
    let original = vec![song("A"), song("B"), song("C")];
    let mixed = vec![song("A"), song("C"), song("B")];
    lib.add(&pid, original.clone());
    lib.set_pos(&pid, 1);
    lib.flush_on_exit();
    let previous = dir.join(&lib.files[&pid].file);
    let before = fs::read(&path)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)?;
    lib.apply_mix(&pid, mixed.clone(), vec![0, 2, 1], "", false);
    lib.flush_on_exit();
    for _ in 0..2 {
        assert!(lib.can_retry());
        assert_eq!(fs::read(&path)?, before);
        let saved = Library::load(temp.path());
        let p = saved.get(&pid).unwrap();
        assert_eq!(&*p.tracks, &original);
        assert_eq!(p.tracks[p.pos]["title"], "B");
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
        lib.retry_save();
    }
    drop(lock);
    lib.retry_save();
    assert!(lib.save_error().is_none());
    let saved = Library::load(temp.path());
    let p = saved.get(&pid).unwrap();
    assert_eq!(&*p.tracks, &mixed);
    assert_eq!(p.tracks[p.pos]["title"], "B");
    assert_eq!(p.name, "Вечер");
    assert!(!previous.exists());
    assert_eq!(fs::read_dir(&dir)?.count(), 1);
    Ok(())
}

#[test]
fn cleanup_leaves_a_file_replaced_after_loading() -> Result<()> {
    let temp = tempdir()?;
    let mut lib = Library::load(temp.path());
    let pid = lib.active.clone();
    let file = temp.path().join("Playlists").join(&lib.files[&pid].file);
    fs::write(&file, b"external replacement")?;
    lib.add(&pid, vec![json!({"url":"a"})]);
    assert!(lib.save_error().is_none());
    assert_eq!(fs::read(file)?, b"external replacement");
    let saved = Library::load(temp.path());
    assert_eq!(saved.get(&pid).unwrap().tracks[0]["url"], "a");
    Ok(())
}

#[test]
fn failed_batch_retires_only_files_it_created() -> Result<()> {
    let temp = tempdir()?;
    let path = temp.path().join("playlists.json");
    let dir = folder(&path);
    let mut lib = Library::load(temp.path());
    let a = lib.active.clone();
    let b = lib.create("Other", false, "");
    for id in [&a, &b] {
        lib.add(id, vec![json!({"url":"a"})]);
    }
    for id in [&a, &b] {
        lib.update_tracks(id, vec![(0, "a".into(), json!({"duration":120}))]);
    }
    let batch = prepare(&lib, &path)?;
    let first = dir.join(&batch.writes[0].1);
    let collision = dir.join(&batch.writes[1].1);
    fs::write(&collision, b"other")?;
    lib.publish(Ok(batch));
    assert!(lib.can_retry());
    assert!(!first.exists());
    assert_eq!(fs::read(&collision)?, b"other");
    let saved = Library::load(temp.path());
    for id in [&a, &b] {
        assert!(saved.get(id).unwrap().tracks[0].get("duration").is_none());
    }
    lib.retry_save();
    assert!(lib.save_error().is_none());
    assert_eq!(fs::read(&collision)?, b"other");
    assert_eq!(fs::read_dir(&dir)?.count(), 3);
    let saved = Library::load(temp.path());
    for id in [&a, &b] {
        assert_eq!(saved.get(id).unwrap().tracks[0]["duration"], 120);
    }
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
