use super::*;
use std::{fs, io::Cursor, process::Command};

fn sample(n: usize, seed: u64) -> Vec<u8> {
    let mut state = seed;
    (0..n)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

fn round_trip(before: &[u8], after: &[u8]) -> Vec<u8> {
    let mut patch = Vec::new();
    let len = encode(before, before.len() as u64, after, &mut patch, u64::MAX)
        .unwrap()
        .unwrap();
    assert_eq!(len, patch.len() as u64);
    let mut result = Vec::new();
    apply(
        &mut Cursor::new(before),
        patch.as_slice(),
        &mut result,
        after.len() as u64,
    )
    .unwrap();
    assert_eq!(result, after);
    patch
}

#[test]
fn insert_shift_modify_and_truncate_resynchronise() {
    let before = sample(4 << 20, 1234);
    let mut after = before.clone();
    after.splice(..2, *b"Edited near the start");
    after.splice(81771..106111, [1, 2, 3, 4]);
    after[2 << 20..(2 << 20) + 4096].fill(0);
    after.truncate(after.len() - 111);
    assert!(round_trip(&before, &after).len() < before.len() / 8);
    assert!(round_trip(&before, &before).len() < before.len() / 64);
    round_trip(&before, &[]);
    round_trip(&[], &after[..7]);
    round_trip(&[], &[]);
    round_trip(&vec![0; 128000], &vec![0; 164000]);
}

#[test]
fn unrelated_files_stop_at_budget_and_bad_local_data_is_not_sent() {
    let before = vec![0; 1 << 20];
    let after = vec![1; 1 << 20];
    let mut patch = Vec::new();
    assert_eq!(
        encode(&before[..], 1 << 20, &after[..], &mut patch, 120000).unwrap(),
        None
    );
    assert!(patch.len() <= 120000 + BUFFER + 5);
    let mut base = tempfile::tempfile().unwrap();
    base.write_all(&before).unwrap();
    let mut snapshot = tempfile::tempfile().unwrap();
    snapshot.write_all(&before).unwrap();
    assert!(prepare(base, snapshot, 1 << 20, [0; 32]).is_err());
}

#[test]
fn invalid_streams_are_rejected_even_after_the_last_byte_of_output() {
    let check = |tail: &[u8], expected| {
        let bytes = [&MAGIC[..], tail].concat();
        apply(
            &mut Cursor::new(b"abc"),
            bytes.as_slice(),
            io::sink(),
            expected,
        )
        .is_err()
    };
    for bytes in [
        &[][..],
        &[0],
        &[1, b'a', 0, 0],
        &[0x55, 0],
        &[1, b'a'],
        &[2, b'a', 0],
        &[0x45, 3, 1, 0],
        &[0x45, 0, 0, 0],
        &[0x41, 0, 0],
        &[0x44, 1, 0, 0, 0, 0, 0, 0, 0, 0],
        &[0x51, 255, 255, 255, 255, 255, 255, 255, 255, 1, 0],
    ] {
        assert!(check(bytes, 1));
    }
    let mut flood = [0x45, 0, 1].repeat(8192);
    flood.push(0);
    assert!(check(&flood, 8192));
    assert!(!check(&[0x45, 1, 2, 1, b'!', 0], 3));
    let patch = round_trip(b"", b"hello");
    for len in 0..patch.len() {
        assert!(apply(&mut Cursor::new(b""), &patch[..len], io::sink(), 5).is_err());
    }
}

#[test]
fn all_librsync_integer_widths() {
    for op in 0x41u8..=0x54 {
        let mut patch = MAGIC.to_vec();
        patch.push(op);
        if op < 0x45 {
            patch.extend(&2u64.to_be_bytes()[8 - (1 << (op - 0x41))..]);
            patch.extend(b"bc");
        } else {
            let code = op - 0x45;
            patch.extend(&1u64.to_be_bytes()[8 - (1 << (code / 4))..]);
            patch.extend(&2u64.to_be_bytes()[8 - (1 << (code % 4))..]);
        }
        patch.push(0);
        let mut result = Vec::new();
        apply(&mut Cursor::new(b"abcd"), patch.as_slice(), &mut result, 2).unwrap();
        assert_eq!(result, b"bc");
    }
}

#[test]
#[ignore = "requires the independent rdiff utility on PATH"]
fn rdiff_interop() {
    let temp = tempfile::tempdir().unwrap();
    let p = temp.path();
    let run = |args: &[&str]| {
        assert!(
            Command::new("rdiff")
                .current_dir(p)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    let len = 64 << 20;
    let before = sample(len, 456);
    let mut after = before.clone();
    after[13 << 20..(13 << 20) + 4096].fill(1);
    let patch = round_trip(&before, &after);
    fs::write(p.join("base"), &before).unwrap();
    fs::write(p.join("changed"), &after).unwrap();
    fs::write(p.join("ours"), &patch).unwrap();
    run(&["patch", "base", "ours", "output"]);
    assert_eq!(fs::read(p.join("output")).unwrap(), after);
    run(&["signature", "base", "sig"]);
    run(&["delta", "sig", "changed", "theirs"]);
    let theirs = fs::read(p.join("theirs")).unwrap();
    let mut out = Vec::new();
    apply(
        &mut Cursor::new(&before),
        theirs.as_slice(),
        &mut out,
        len as u64,
    )
    .unwrap();
    assert_eq!(out, after);
    eprintln!(
        "file {len}, changed 4096, PineDock patch {}, rdiff patch {}",
        patch.len(),
        theirs.len()
    );
    assert!(patch.len() < len / 64);
}
