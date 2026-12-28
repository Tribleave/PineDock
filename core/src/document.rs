// SPDX-License-Identifier: MIT
//! One immutable file descriptor per interactive reader. The daemon never
//! receives a path for subsequent ranges and never rereads a newer revision.
use super::{File, Result, STANDARD, Value, field, json, local, tr};
use base64::Engine as _;
use std::os::unix::fs::FileExt;

pub const CHUNK: usize = 256 * 1024;
const INVALID: &str = "PDF 文件无效或已损坏。";
const CLOSED: &str = "文档已关闭，请重新打开。";

#[derive(Default)]
pub(super) struct Reader {
    serial: u64,
    document: Option<(File, u64)>,
}

impl Reader {
    pub fn open(&mut self, file: File) -> Result<Value> {
        self.clear();
        let len = local(file.metadata())?.len();
        let mut bytes = vec![0; len.min(CHUNK as u64) as usize];
        local(file.read_exact_at(&mut bytes, 0))?;
        if !bytes[..bytes.len().min(1024)]
            .windows(5)
            .any(|s| s == b"%PDF-")
        {
            return Err(tr(INVALID).into());
        }
        self.serial = self.serial.wrapping_add(1);
        self.document = Some((file, len));
        Ok(
            json!({"kind":"pdf","document":self.serial.to_string(),"length":len,
            "chunk":CHUNK,"data":STANDARD.encode(bytes),"truncated":false}),
        )
    }

    pub fn clear(&mut self) {
        self.document = None;
    }

    pub fn command(&mut self, action: &str, kw: &Value) -> Result<Value> {
        let matches = field(kw, "document")? == self.serial.to_string();
        if action == "pdf_close" {
            if matches {
                self.clear();
            }
            return Ok(json!({}));
        }
        let Some((file, size)) = &self.document else {
            return Err(tr(CLOSED).into());
        };
        if !matches {
            return Err(tr(CLOSED).into());
        }
        let err = tr("无效的 PDF 读取范围。");
        let start = kw["start"].as_u64().ok_or(err)?;
        let end = kw["end"].as_u64().ok_or(err)?;
        if end > *size || start >= end || end - start > CHUNK as u64 {
            return Err(err.into());
        }
        let mut bytes = vec![0; (end - start) as usize];
        local(file.read_exact_at(&mut bytes, start))?;
        Ok(json!(STANDARD.encode(bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn sample() -> File {
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(b"%PDF-1.4\n").unwrap();
        f.set_len(CHUNK as u64).unwrap();
        f.write_all_at(b"%%EOF", CHUNK as u64).unwrap();
        f
    }
    #[test]
    fn bounded_ranges_cannot_read_another_document() {
        let mut reader = Reader::default();
        assert!(reader.open(tempfile::tempfile().unwrap()).is_err());
        let first = reader.open(sample()).unwrap();
        assert_eq!(first["length"], CHUNK + 5);
        assert_eq!(
            STANDARD
                .decode(first["data"].as_str().unwrap())
                .unwrap()
                .len(),
            CHUNK
        );
        let mut range = json!({"document":first["document"],"start":CHUNK,"end":CHUNK+5});
        assert_eq!(
            reader.command("pdf_read", &range).unwrap(),
            STANDARD.encode(b"%%EOF")
        );
        let second = reader.open(sample()).unwrap();
        assert!(reader.command("pdf_read", &range).is_err());
        reader.command("pdf_close", &range).unwrap();
        range["document"] = second["document"].clone();
        assert!(reader.command("pdf_read", &range).is_ok());
        for (start, end) in [(0, CHUNK + 1), (20, 20), (CHUNK, 1), (CHUNK, CHUNK + 6)] {
            assert!(
                reader
                    .command(
                        "pdf_read",
                        &json!({"document":range["document"],"start":start,"end":end})
                    )
                    .is_err()
            );
        }
        reader.command("pdf_close", &range).unwrap();
        assert!(reader.command("pdf_read", &range).is_err());
    }
}
