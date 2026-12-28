// SPDX-License-Identifier: MIT
//! These tests operate only on temporary stores and compile-time demo files.
use super::*;
use std::os::unix::fs::FileExt as _;
const S: &str = "scope";
const PLAN: &str = "/山径徒步计划.md";
const LIMIT: i64 = 1048576;

fn init() -> (tempfile::TempDir, Cache) {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = Cache::new(dir.path()).unwrap();
    cache
        .remember(S, "/", Source::Demo.listing("home", "/").unwrap())
        .unwrap();
    (dir, cache)
}

fn hydrate(c: &mut Cache, p: &str, pin: bool) {
    let e = c.lookup(S, p, None).unwrap();
    c.acquire(&e, pin, &Source::Demo, "home", LIMIT).unwrap();
}

fn transfer(c: &mut Cache) -> Transfer {
    let e = c.lookup(S, PLAN, None).unwrap();
    let Prepared::Miss(t) = c.prepare(&e, false).unwrap() else {
        panic!("expected a cache miss")
    };
    *t
}

fn disk(c: &Cache) -> u64 {
    fs::read_dir(&c.objects)
        .unwrap()
        .map(|p| p.unwrap().metadata().unwrap().len())
        .sum()
}

#[test]
fn failed_publication_only_unlinks_its_own_object() {
    let (dir, mut c) = init();
    let stray = c.objects.join("data-unindexed");
    fs::write(&stray, b"preserve").unwrap();
    c.db.execute_batch("CREATE TRIGGER fail BEFORE UPDATE OF obj ON entries BEGIN SELECT RAISE(ABORT,'probe'); END;").unwrap();
    let e = c.lookup(S, PLAN, None).unwrap();
    for _ in 0..3 {
        assert!(c.acquire(&e, false, &Source::Demo, "home", 500).is_err());
    }
    c.db.execute_batch("DROP TRIGGER fail").unwrap();
    assert_eq!(disk(&c), 8);
    drop(c);
    let mut c = Cache::new(dir.path()).unwrap();
    assert_eq!(c.stats(S, 500).unwrap()["untracked"], 8);
    assert_eq!(c.stats("other", 500).unwrap()["untracked"], 8);
    assert_eq!(c.trim(1, None).unwrap(), 0);
    hydrate(&mut c, PLAN, false);
    assert_eq!(c.trim(500, Some(S)).unwrap(), e.node.size);
    assert_eq!(disk(&c), 8);
    assert_eq!(fs::read(stray).unwrap(), b"preserve");
    println!("3 injected failures: leaked 0 B, unrelated 8 B preserved");
}

#[test]
fn lost_index_reports_untracked_without_reclaiming() {
    let (dir, mut c) = init();
    hydrate(&mut c, PLAN, true);
    let saved = disk(&c);
    let backup = dir.path().join("index-backup");
    drop(c);
    fs::rename(dir.path().join("cache.sqlite3"), backup).unwrap();
    let mut c = Cache::new(dir.path()).unwrap();
    let stats = c.stats(S, 1).unwrap();
    assert_eq!(stats["untracked"], saved);
    assert_eq!(stats["used"], 0);
    assert_eq!(c.trim(1, None).unwrap(), 0);
    assert_eq!(disk(&c), saved);
    println!("lost index: {stats}");
}

#[test]
fn intervening_revision_cancels_transfer() {
    let (_dir, mut c) = init();
    let transfer = transfer(&mut c);
    let mut nodes = Source::Demo.listing("home", "/").unwrap();
    for n in &mut nodes {
        n.version.push('x');
    }
    c.remember(S, "/", nodes).unwrap();
    let downloaded = transfer.download(&Source::Demo, "home").unwrap();
    assert!(c.finish(downloaded, true, LIMIT).is_err());
    assert_eq!(disk(&c), 0);
    assert!(!c.lookup(S, PLAN, None).unwrap().pinned);
}

#[test]
fn simultaneous_finishes_share_one_object_and_keep_pin() {
    let (_dir, mut c) = init();
    let a = transfer(&mut c);
    let b = transfer(&mut c);
    let f1 = c
        .finish(a.download(&Source::Demo, "home").unwrap(), false, LIMIT)
        .unwrap();
    let f2 = c
        .finish(b.download(&Source::Demo, "home").unwrap(), true, LIMIT)
        .unwrap();
    assert_eq!(f1.metadata().unwrap().ino(), f2.metadata().unwrap().ino());
    assert_eq!(disk(&c), f1.metadata().unwrap().len());
    assert!(c.lookup(S, PLAN, None).unwrap().pinned);
}

fn wchar() -> Option<u64> {
    fs::read_to_string("/proc/thread-self/io")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("wchar: "))?
        .parse()
        .ok()
}

#[test]
fn repeated_read_only_access_batches_one_update() {
    let (dir, mut c) = init();
    hydrate(&mut c, PLAN, false);
    let reader = Connection::open(dir.path().join("cache.sqlite3")).unwrap();
    let version = || {
        reader
            .query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let before = version();
    let e = c.lookup(S, PLAN, None).unwrap();
    let start = c.db.total_changes();
    let writes = wchar();
    for _ in 0..100 {
        let (file, fetched) = c
            .acquire(&e, false, &Source::Offline, "home", LIMIT)
            .unwrap();
        assert!(!fetched);
        assert_eq!(file.read_at(&mut [0], 0).unwrap(), 1);
        assert_eq!(version(), before);
    }
    let bytes = wchar().zip(writes).map(|(end, begin)| end - begin);
    assert_eq!(c.db.total_changes(), start);
    assert_eq!(c.recent.len(), 1);
    c.flush_recent().unwrap();
    assert_eq!(c.db.total_changes() - start, 1);
    assert_ne!(version(), before);
    println!("100 cached first reads: 0 updates before flush, wchar={bytes:?}; 1 batched update");
}

#[test]
fn stats_reuse_invalidate_and_revalidate() {
    let (_dir, mut c) = init();
    assert_eq!(c.eviction_epoch(), 0);
    hydrate(&mut c, PLAN, false);
    let e = c.lookup(S, PLAN, None).unwrap();
    for _ in 0..100 {
        assert_eq!(c.stats(S, LIMIT).unwrap()["used"], e.node.size);
    }
    assert_eq!(c.summary_scans.get(), 1);
    c.prepare(&e, true).unwrap();
    assert_eq!(c.stats(S, LIMIT).unwrap()["pinned"], e.node.size);
    assert_eq!(c.trim(1, None).unwrap(), 0);
    assert_eq!(c.eviction_epoch(), 0);
    c.unpin(&c.lookup(S, PLAN, None).unwrap(), LIMIT).unwrap();
    assert_eq!(c.stats(S, LIMIT).unwrap()["pinned"], 0);
    fs::remove_file(c.object(e.obj.as_deref().unwrap()).unwrap()).unwrap();
    c.summary.get_mut().as_mut().unwrap().checked -= VALIDATION_INTERVAL;
    assert_eq!(c.stats(S, LIMIT).unwrap()["used"], 0);
}

#[test]
fn summary_scale_and_eviction_epoch() {
    let (_dir, mut c) = init();
    let tx = c.db.transaction().unwrap();
    for i in 0..2000 {
        let obj = format!("data-{i:024}");
        fs::write(c.objects.join(&obj), [1u8; 256]).unwrap();
        tx.execute("INSERT INTO entries(scope,parent,path,rev,id,dir,size,mtime,version,obj) VALUES(?1,'/',?2,'v',?2,0,256,0,'v',?3)",params![S,format!("/t{i}"),obj]).unwrap();
    }
    tx.commit().unwrap();
    let start = Instant::now();
    for _ in 0..100 {
        assert_eq!(c.stats(S, LIMIT).unwrap()["count"], 2000);
    }
    let elapsed = start.elapsed();
    assert_eq!(c.summary_scans.get(), 1);
    let start = Instant::now();
    let freed = c.trim(256, None).unwrap();
    println!(
        "100 summaries x 2000 objects in {elapsed:?}, 1 scan; trim 1999 in {:?}",
        start.elapsed()
    );
    assert_eq!(freed, 511744);
    assert_eq!(c.eviction_epoch(), 1);
    assert_eq!(c.stats(S, LIMIT).unwrap()["count"], 1);
    c.trim(256, None).unwrap();
    assert_eq!(c.eviction_epoch(), 1);
    c.trim(256, Some(S)).unwrap();
    assert_eq!(c.eviction_epoch(), 2);
    assert!(c.evict(&c.lookup(S, PLAN, None).unwrap()).is_err());
}

#[test]
fn deleted_parent_preserves_recoverable_pins() {
    let (dir, mut c) = init();
    let p = "/项目文档/欢迎使用 PineDock.md";
    c.remember(
        S,
        "/项目文档",
        Source::Demo.listing("home", "/项目文档").unwrap(),
    )
    .unwrap();
    hydrate(&mut c, p, true);
    hydrate(&mut c, "/项目文档/镜头表.csv", false);
    let rev = c.lookup(S, p, None).unwrap().rev;
    c.remember(S, "/", vec![]).unwrap();
    drop(c);
    let mut c = Cache::new(dir.path()).unwrap();
    assert!(!c.indexed(S, "/项目文档").unwrap());
    assert!(c.lookup(S, p, None).is_err());
    let e = c.lookup(S, p, Some(&rev)).unwrap();
    assert!(e.stale && e.cached && e.pinned);
    let mut buf = vec![];
    c.acquire(&e, false, &Source::Offline, "home", 1)
        .unwrap()
        .0
        .read_to_end(&mut buf)
        .unwrap();
    assert_eq!(
        buf,
        include_bytes!("../../../demo/项目文档/欢迎使用 PineDock.md")
    );
    assert_eq!(c.trim(1, Some(S)).unwrap(), 0);
    assert_eq!(c.entries(S, None).unwrap().len(), 1);
    c.evict(&e).unwrap();
    assert_eq!(disk(&c), 0);
}

#[test]
fn shared_first_reads_do_not_write_until_flush() {
    let d = tempfile::tempdir().unwrap();
    let app = crate::App::new(d.path().join("db"), d.path().join("mount"), true).unwrap();
    let held = app.shared.open_file(PLAN).unwrap();
    let mut buffer = [0];
    let begin = wchar();
    for _ in 0..100 {
        assert_eq!(held.read_at(&mut buffer, 0).unwrap(), 1);
    }
    let shared = wchar().zip(begin).map(|(end, start)| end - start);
    let before = app.lock().unwrap().cache.db.total_changes();
    let begin = wchar();
    for _ in 0..100 {
        let file = app.shared.open_file(PLAN).unwrap();
        assert_eq!(file.read_at(&mut buffer, 0).unwrap(), 1);
    }
    let independent = wchar().zip(begin).map(|(end, start)| end - start);
    assert_eq!(app.lock().unwrap().cache.db.total_changes(), before);
    println!("100 one-byte reads wchar: held handle={shared:?}, repeated opens={independent:?}");
}

#[test]
fn pressure_flushes_latest_read_order_and_ordinary_reads_coalesce() {
    let (_dir, mut c) = init();
    let second = "/拍摄器材清单.csv";
    hydrate(&mut c, PLAN, false);
    hydrate(&mut c, second, false);
    let e = c.lookup(S, PLAN, None).unwrap();
    let before = c.db.total_changes();
    c.last_flush -= TOUCH_INTERVAL;
    c.prepare(&e, false).unwrap();
    assert_eq!(c.db.total_changes() - before, 1);
    c.prepare(&e, false).unwrap();
    assert_eq!(c.db.total_changes() - before, 1);
    assert_eq!(c.recent.len(), 1);
    c.trim(e.node.size, None).unwrap();
    assert!(c.recent.is_empty());
    assert!(c.lookup(S, PLAN, None).unwrap().cached);
    assert!(!c.lookup(S, second, None).unwrap().cached);
}
