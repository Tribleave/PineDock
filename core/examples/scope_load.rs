// SPDX-License-Identifier: MIT
//! Synthetic SQLite workload in a temporary directory. No server or credentials required.
//! Each timing includes serialization. Discard the first sample to measure warm queries.
use pinedock_core::App;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, time::Instant};
fn measure(app: &mut App, action: &str, path: &str, reps: usize) {
    let mut us = vec![];
    let mut length = 0;
    let mut rows = 0;
    for i in 0..=reps {
        let start = Instant::now();
        let value = app.call(action, json!({"path":path})).unwrap();
        let encoded = serde_json::to_vec(&value).unwrap();
        if i > 0 {
            us.push(start.elapsed().as_micros());
        }
        length = encoded.len();
        rows = value["entries"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(value["stats"]["count"].as_u64().unwrap_or(0) as usize);
    }
    us.sort_unstable();
    println!(
        "{action} {path} returned={rows} encoded={length} us min={} median={} max={}",
        us[0],
        us[us.len() / 2],
        us.last().unwrap()
    )
}
fn main() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("data");
    let mp = tmp.path().join("mp");
    let new = || App::new(root.clone(), mp.clone(), false).unwrap();
    drop(new());
    let last = json!({"host":"offline.invalid","port":6690,"username":"example","server_name":""});
    let scope = format!(
        "{:x}",
        Sha256::digest(json!([last, "1"]).to_string().as_bytes())
    );
    fs::write(root.join("preferences.json"),json!({"last":last,"space":"1","sample_v1":true,"spaces":[{"id":"1","name":"Synthetic"}],"limit":2147483648i64}).to_string()).unwrap();
    let mut db = Connection::open(root.join("cache.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO listings(scope,path) VALUES (?1,'/'),(?1,'/small'),(?1,'/rest')",
        [&scope],
    )
    .unwrap();
    let mut prev = 0;
    for (count, avail) in [(2785, 0), (210000, 0), (210000, 2785), (210000, 10000)] {
        let tx = db.transaction().unwrap();
        if count > prev {
            tx.execute("WITH RECURSIVE n(id) AS (SELECT ?1 UNION ALL SELECT id+1 FROM n WHERE id<?2) INSERT INTO entries(scope,parent,path,rev,id,dir,size,mtime,version) SELECT ?3,CASE WHEN id<=2785 THEN '/' WHEN id<=2885 THEN '/small' ELSE '/rest' END, CASE WHEN id<=2785 THEN '/' WHEN id<=2885 THEN '/small/' ELSE '/rest/' END || printf('%08d.cpp',id),printf('%064x',id),id,0,1,1778888888,printf('%064x',id) FROM n",params![prev+1,count,scope]).unwrap();
        }
        for id in 1..=avail {
            if avail == 10000 && id <= 2785 {
                continue;
            }
            let obj = format!("data-{id:024}");
            fs::write(root.join("objects").join(&obj), b"a").unwrap();
            tx.execute(
                "UPDATE entries SET obj=?1 WHERE scope=?2 and path=?3",
                params![
                    obj,
                    scope,
                    format!(
                        "{}{id:08}.cpp",
                        if id <= 2785 {
                            "/"
                        } else if id <= 2885 {
                            "/small/"
                        } else {
                            "/rest/"
                        }
                    )
                ],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        prev = count;
        println!("metadata {count} cached {avail}");
        let mut app = new();
        let state = app.call("state", Value::Null).unwrap();
        assert_eq!(state["stats"]["count"], avail);
        assert_eq!(state["online"], false);
        measure(&mut app, "state", "/", 15);
        measure(&mut app, "list", "/", 7);
        if count > 2785 {
            measure(&mut app, "list", "/small", 7);
        }
    }
}
